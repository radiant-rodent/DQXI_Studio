//! BXON tables (read side). Port of `tools/bxon.py` (string pool: `Bxon.parse`, `to_dict`) and
//! `tools/bxon_struct.py` (`StructDecoder`: the structural object graph). The string writer (`encode_utf16`, `Bxon.rebuild`) is at the end (RP3b).

use std::collections::{HashMap, HashSet};

use crate::json::Py;
use crate::pack::ascii_replace;

pub(crate) const MARK: &[u8; 4] = b"&&&&";

fn find(d: &[u8], pat: &[u8], from: usize) -> Option<usize> {
    if from > d.len() {
        return None;
    }
    d[from..].windows(pat.len()).position(|w| w == pat).map(|p| p + from)
}

fn u16s(b: &[u8]) -> Vec<u16> {
    b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

/// Strict `bytes.decode("utf-16-le")` (None on odd length or unpaired surrogate).
fn utf16_strict(b: &[u8]) -> Option<String> {
    if b.len() % 2 == 1 {
        return None;
    }
    String::from_utf16(&u16s(b)).ok()
}

/// `bytes.decode("utf-16-le", "replace")`.
fn utf16_replace(b: &[u8]) -> String {
    let mut s = String::from_utf16_lossy(&u16s(b));
    if b.len() % 2 == 1 {
        s.push('\u{FFFD}');
    }
    s
}

const TEXT_RANGES: [(u32, u32); 9] = [
    (0x20, 0x7F),
    (0xA0, 0x100),
    (0x2000, 0x2070),
    (0x2100, 0x27C0),
    (0x3000, 0x3100),
    (0x3200, 0x3400),
    (0x4E00, 0xA000),
    (0xE000, 0xF000),
    (0xFF00, 0xFFF0),
];

fn is_text_char(o: u32) -> bool {
    TEXT_RANGES.iter().any(|&(a, b)| a <= o && o < b)
}

/// `valid_text`: looks like game text.
pub fn valid_text(s: &str) -> bool {
    let cs: Vec<u32> = s.chars().map(|c| c as u32).collect();
    let mut printable = 0;
    let mut i = 0;
    while i < cs.len() {
        let o = cs[i];
        if o == 0x04 {
            i += 2;
            continue;
        }
        if matches!(o, 0x01 | 0x02 | 0x03 | 0x09 | 0x0A | 0x0D) {
        } else if o < 0x20 || !is_text_char(o) {
            return false;
        } else {
            printable += 1;
        }
        i += 1;
    }
    printable > 0
}

/// `decode_utf16`: UTF-16LE with the editor's control tags (`{ruby:a|b}`, `{v:X}`, `{CR}`, ...).
pub fn decode_utf16(raw: &[u8]) -> String {
    let s: Vec<char> = match utf16_strict(raw) {
        Some(s) => s.chars().collect(),
        None => raw.iter().map(|&b| b as char).collect(), // latin-1
    };
    let find_from = |c: char, from: usize| (from..s.len()).find(|&i| s[i] == c);
    let mut out = String::new();
    let n = s.len();
    let mut i = 0;
    while i < n {
        let ch = s[i];
        if ch == '\x01'
            && let Some(j) = find_from('\x02', i + 1)
                && let Some(k) = find_from('\x03', j + 1) {
                    out.push_str("{ruby:");
                    out.extend(&s[i + 1..j]);
                    out.push('|');
                    out.extend(&s[j + 1..k]);
                    out.push('}');
                    i = k + 1;
                    continue;
                }
        if ch == '\x04' && i + 1 < n {
            out.push_str(&format!("{{v:{:X}}}", s[i + 1] as u32));
            i += 2;
            continue;
        }
        if ch == '\r' {
            out.push_str("{CR}");
        } else if ch == '\x1f' {
            out.push_str("{PAGE}");
        } else if (ch as u32) < 0x20 && ch != '\n' && ch != '\t' {
            out.push_str(&format!("{{c{:02X}}}", ch as u32));
        } else {
            out.push(ch);
        }
        i += 1;
    }
    out
}

/// `payload.rstrip(b"@")`, then pad back to even length with one '@' (shared by the checks).
fn body_of(payload: &[u8]) -> Vec<u8> {
    let end = payload.iter().rposition(|&b| b != b'@').map_or(0, |p| p + 1);
    let mut body = payload[..end].to_vec();
    if body.len() % 2 == 1 {
        body.push(b'@');
    }
    body
}

fn as_string(payload: &[u8], at_eof: bool) -> Option<Vec<u8>> {
    if payload.len() < 4 || (payload.len() % 4 != 0 && !at_eof) {
        return None;
    }
    let body = body_of(payload);
    if body.len() < 2 || &body[body.len() - 2..] != b"\0\0" {
        return None;
    }
    if payload.len() - body.len() > 7 {
        return None;
    }
    let content = &body[..body.len() - 2];
    if content.len() % 2 == 1 {
        return None;
    }
    if content.chunks_exact(2).any(|c| c == [0, 0]) {
        return None;
    }
    if content.is_empty() {
        return None;
    }
    let s = utf16_strict(content)?;
    if valid_text(&s) { Some(content.to_vec()) } else { None }
}

/// `bxon._is_string_block` (the pool's looser check).
fn is_string_block_pool(payload: &[u8]) -> bool {
    let body = body_of(payload);
    if body.len() < 2 || &body[body.len() - 2..] != b"\0\0" || payload.len() - body.len() > 7 {
        return false;
    }
    !body[..body.len() - 2].chunks_exact(2).any(|c| c == [0, 0])
}

/// `bxon_struct._is_string_block` (requires valid text).
fn is_string_block_struct(payload: &[u8]) -> bool {
    let body = body_of(payload);
    if body.len() < 2 || &body[body.len() - 2..] != b"\0\0" || payload.len() - body.len() > 7 {
        return false;
    }
    let content = &body[..body.len() - 2];
    if content.is_empty() || content.len() % 2 == 1 {
        return false;
    }
    if content.windows(2).any(|w| w == [0, 0]) {
        return false; // python: b"\0\0" in content (any alignment)
    }
    utf16_strict(content).is_some_and(|s| valid_text(&s))
}

#[derive(Clone, Debug)]
pub struct BxonString {
    pub offset: usize,
    pub capacity: usize,
    pub raw: Vec<u8>,
    pub refs: Vec<usize>,
}

pub struct Bxon<'a> {
    pub data: &'a [u8],
    pub type_name: String,
    pub strings: Vec<BxonString>,
}

fn type_name(data: &[u8]) -> String {
    let t = &data[0x0C.min(data.len())..0x20.min(data.len())];
    ascii_replace(&t[..t.iter().position(|&b| b == 0).unwrap_or(t.len())])
}

impl<'a> Bxon<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Bxon<'a>, String> {
        if data.len() < 4 || &data[..4] != b"BXON" {
            return Err("not BXON format".into());
        }
        let n = data.len();
        let mut starts = Vec::new();
        let mut pos = find(data, MARK, 0x20);
        while let Some(p) = pos {
            if p % 4 == 0 {
                starts.push(p + 4);
                pos = find(data, MARK, p + 4);
            } else {
                pos = find(data, MARK, p + 1);
            }
        }
        let bounds: Vec<usize> = starts.iter().skip(1).copied().chain(std::iter::once(n + 4)).collect();
        let mut strings: HashMap<usize, BxonString> = HashMap::new();
        let mut block_size: HashMap<usize, usize> = HashMap::new();
        for (&s, &nxt) in starts.iter().zip(&bounds) {
            let end = nxt - 4;
            let payload = &data[s.min(n)..end.min(n).max(s.min(n))];
            if let Some(st) = as_string(payload, end == n) {
                strings.insert(s, BxonString { offset: s, capacity: payload.len(), raw: st, refs: Vec::new() });
            }
            block_size.insert(s, end.saturating_sub(s));
        }
        let words: Vec<u32> = data.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        let block_starts: HashSet<usize> = starts.iter().copied().collect();
        let pointer_array = |s: usize| -> bool {
            let size = block_size[&s];
            if size == 0 || size % 4 != 0 {
                return false;
            }
            (0..size / 4).all(|i| {
                let w = words.get((s >> 2) + i).copied().unwrap_or(0);
                w != 0 && block_starts.contains(&((s as u64 + 4 * i as u64 + w as u64) as u32 as usize))
            })
        };
        let stringish: HashSet<usize> = starts
            .iter()
            .zip(&bounds)
            .filter(|&(&s, &nxt)| strings.contains_key(&s) || is_string_block_pool(&data[s.min(n)..(nxt - 4).min(n).max(s.min(n))]))
            .map(|(&s, _)| s)
            .collect();
        let ambiguous: HashSet<usize> = stringish.iter().copied().filter(|&s| pointer_array(s)).collect();
        let (refs, arrays) = structural_refs(n, &words, &block_size, &strings, &stringish, &ambiguous);
        for base in arrays {
            strings.remove(&base);
        }
        for (t, positions) in refs {
            if let Some(s) = strings.get_mut(&t) {
                let mut p: Vec<usize> = positions.into_iter().collect::<HashSet<_>>().into_iter().collect();
                p.sort_unstable();
                s.refs.extend(p);
            }
        }
        let mut strings: Vec<BxonString> = strings.into_values().collect();
        strings.sort_by_key(|s| s.offset);
        Ok(Bxon { data, type_name: type_name(data), strings })
    }

    pub fn to_py(&self) -> Py {
        let mut d = Py::dict();
        d.set("type", self.type_name.as_str());
        d.set("raw_size", self.data.len());
        d.set("strings_count", self.strings.len());
        d.set(
            "strings",
            Py::List(
                self.strings
                    .iter()
                    .map(|s| {
                        let mut e = Py::dict();
                        e.set("offset", s.offset);
                        e.set("capacity", s.capacity);
                        e.set("text", decode_utf16(&s.raw));
                        e.set("refs", s.refs.clone());
                        e
                    })
                    .collect(),
            ),
        );
        d
    }
}

fn structural_refs(
    n: usize,
    words: &[u32],
    block_size: &HashMap<usize, usize>,
    strings: &HashMap<usize, BxonString>,
    stringish: &HashSet<usize>,
    ambiguous: &HashSet<usize>,
) -> (HashMap<usize, Vec<usize>>, HashSet<usize>) {
    let u32at = |p: i64| -> Option<u32> {
        if p < 0 || p as usize + 4 > n || p & 3 != 0 { None } else { Some(words[(p >> 2) as usize]) }
    };
    let rel = |p: i64| -> Option<usize> {
        match u32at(p) {
            Some(v) if v != 0 => Some(((p as u64 + v as u64) & 0xFFFF_FFFF) as usize),
            _ => None,
        }
    };
    let mut refs: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut queue: Vec<(usize, usize, usize)> = Vec::new();
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    let push_array = |queue: &mut Vec<(usize, usize, usize)>, base: usize, count: usize| -> bool {
        let Some(&size) = block_size.get(&base) else { return false };
        if count == 0 || size % count != 0 || (size / count) % 4 != 0 || size == 0 {
            return false;
        }
        queue.push((base, count, size / count));
        true
    };
    if let (Some(root_count), Some(root_target)) = (u32at(0x20), rel(0x24))
        && root_count != 0 {
            push_array(&mut queue, root_target, root_count as usize);
        }
    while let Some((base, count, esize)) = queue.pop() {
        if !seen.insert((base, esize)) {
            continue;
        }
        let mut k = 0;
        while k < esize {
            let col: Vec<i64> = (0..count).map(|i| (base + i * esize + k) as i64).collect();
            if k + 8 <= esize {
                let mut ok = true;
                let mut targets = Vec::new();
                for &p in &col {
                    let (c, v) = (u32at(p), u32at(p + 4));
                    if c == Some(0) && v == Some(0) {
                        continue;
                    }
                    let (Some(c), Some(v)) = (c, v) else {
                        ok = false;
                        break;
                    };
                    if c == 0 || v == 0 || c > 0x10_0000 {
                        ok = false;
                        break;
                    }
                    let t = ((p as u64 + 4 + v as u64) & 0xFFFF_FFFF) as usize;
                    let size = block_size.get(&t).copied();
                    let c = c as usize;
                    let bad_size = match size {
                        None => true,
                        Some(sz) => sz % c != 0 || (sz / c) % 4 != 0 || sz == 0,
                    };
                    if (stringish.contains(&t) && !ambiguous.contains(&t)) || bad_size {
                        ok = false;
                        break;
                    }
                    targets.push((t, c));
                }
                if ok && !targets.is_empty() {
                    for (t, c) in targets {
                        push_array(&mut queue, t, c);
                    }
                    k += 8;
                    continue;
                }
            }
            let nonzero: Vec<(i64, usize)> = col.iter().filter_map(|&p| rel(p).map(|t| (p, t))).collect();
            if !nonzero.is_empty() && nonzero.iter().all(|(_, t)| stringish.contains(t)) {
                for &(p, t) in &nonzero {
                    if strings.contains_key(&t) {
                        refs.entry(t).or_default().push(p as usize);
                    }
                }
            } else if !nonzero.is_empty() && nonzero.iter().all(|(_, t)| block_size.contains_key(t) && !stringish.contains(t)) {
                for &(_, t) in &nonzero {
                    push_array(&mut queue, t, 1);
                }
            }
            k += 4;
        }
    }
    let arrays = seen.into_iter().map(|(b, _)| b).collect();
    (refs, arrays)
}

// ---------------------------------------------------------------------------
// StructDecoder
// ---------------------------------------------------------------------------

struct Block {
    start: usize,
    end: usize,
}

/// `level_records.GuidedDecoder`: in bytes appended after `base_len` only `known` words are pointers, and an
/// original word may point past `base_len` only when it is in `known`.
struct Guide {
    known: HashSet<usize>,
    base_len: usize,
}

pub struct StructDecoder<'a> {
    data: std::borrow::Cow<'a, [u8]>,
    blocks: HashMap<usize, Block>,
    seen: HashSet<(usize, usize, usize)>,
    guide: Option<Guide>,
    no_seen: bool,
}

impl<'a> StructDecoder<'a> {
    pub fn new(data: &'a [u8]) -> Result<StructDecoder<'a>, String> {
        if data.len() < 4 || &data[..4] != b"BXON" {
            return Err("not BXON".into());
        }
        let mut starts = Vec::new();
        let mut pos = find(data, MARK, 0x20);
        while let Some(p) = pos {
            if p % 4 == 0 && p + 4 <= data.len() {
                starts.push(p + 4);
            }
            pos = find(data, MARK, p + 4);
        }
        let mut blocks = HashMap::new();
        for (i, &s) in starts.iter().enumerate() {
            let end = if i + 1 < starts.len() { starts[i + 1] - 4 } else { data.len() };
            blocks.insert(s, Block { start: s, end });
        }
        Ok(StructDecoder { data: std::borrow::Cow::Borrowed(data), blocks, seen: HashSet::new(), guide: None, no_seen: false })
    }

    /// `GuidedDecoder(data, known, base_len)`: every 4-aligned `&&&&` starts a block; blocks that start in the
    /// original part keep their original end.
    pub fn guided(data: Vec<u8>, known: HashSet<usize>, base_len: usize) -> Result<StructDecoder<'static>, String> {
        if data.len() < 4 || &data[..4] != b"BXON" {
            return Err("not BXON".into());
        }
        let starts: Vec<usize> = (0x20..data.len().saturating_sub(3)).step_by(4).filter(|&p| &data[p..p + 4] == MARK).map(|p| p + 4).collect();
        let mut blocks = HashMap::new();
        for (i, &s) in starts.iter().enumerate() {
            let mut end = if i + 1 < starts.len() { starts[i + 1] - 4 } else { data.len() };
            if s < base_len {
                end = end.min(base_len);
            }
            blocks.insert(s, Block { start: s, end });
        }
        Ok(StructDecoder { data: std::borrow::Cow::Owned(data), blocks, seen: HashSet::new(), guide: Some(Guide { known, base_len }), no_seen: false })
    }

    /// `dec._seen = _NoSeen()`: expand every occurrence of a repeated block.
    pub fn no_seen(mut self) -> Self {
        self.no_seen = true;
        self
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Payload size of the block that starts at `addr`.
    pub fn block_size(&self, addr: usize) -> Option<usize> {
        self.blocks.get(&addr).map(|b| self.payload(b).len())
    }

    fn payload(&self, b: &Block) -> &[u8] {
        let n = self.data.len();
        let (s, e) = (b.start.min(n), b.end.min(n));
        if s >= e { &[] } else { &self.data[s..e] }
    }

    fn u32(&self, addr: i64) -> Option<u32> {
        if addr < 0 || addr as usize + 4 > self.data.len() || addr & 3 != 0 {
            return None;
        }
        let a = addr as usize;
        Some(u32::from_le_bytes(self.data[a..a + 4].try_into().unwrap()))
    }

    fn stock_target(&self, field: usize, value: u32) -> Option<usize> {
        if value == 0 {
            return None;
        }
        let t = ((field as u64 + value as u64) & 0xFFFF_FFFF) as usize;
        self.blocks.contains_key(&t).then_some(t)
    }

    /// `_target`: the block a self-relative word points at (with the guide's rules when guided).
    pub fn target(&self, field: usize, value: u32) -> Option<usize> {
        match &self.guide {
            None => self.stock_target(field, value),
            Some(g) if g.known.contains(&field) => self.stock_target(field, value),
            Some(g) if field >= g.base_len => None,
            Some(g) => self.stock_target(field, value).filter(|&t| t < g.base_len),
        }
    }

    /// `_array_descriptor`: (target, count, element size) when the pair at `base + off` is an array descriptor.
    pub fn array_descriptor(&self, base: usize, off: usize) -> Option<(usize, usize, usize)> {
        let count = self.u32((base + off) as i64)?;
        let ptr = self.u32((base + off + 4) as i64)?;
        if count == 0 || count > 1_000_000 {
            return None;
        }
        let target = self.target(base + off + 4, ptr)?;
        let payload = self.payload(&self.blocks[&target]);
        let size = payload.len();
        let count = count as usize;
        if size == 0 || size % count != 0 {
            return None;
        }
        let esize = size / count;
        if esize == 0 || esize & 3 != 0 {
            return None;
        }
        if is_string_block_struct(payload) {
            return None;
        }
        Some((target, count, esize))
    }

    fn string_of(payload: &[u8]) -> String {
        let body = body_of(payload);
        utf16_replace(&body[..body.len() - 2])
    }

    fn decode_block(&mut self, addr: usize, count: usize, esize: usize, depth: usize) -> Py {
        let key = (addr, count, esize);
        if !self.no_seen && self.seen.contains(&key) {
            let mut d = Py::dict();
            d.set("$ref", format!("0x{addr:X}"));
            d.set("$count", count);
            d.set("$size", esize);
            return d;
        }
        if depth > 32 {
            let mut d = Py::dict();
            d.set("$ref", format!("0x{addr:X}"));
            d.set("$count", count);
            d.set("$size", esize);
            d.set("$truncated", true);
            return d;
        }
        if !self.no_seen {
            self.seen.insert(key);
        }
        if let Some(b) = self.blocks.get(&addr) {
            let payload = self.payload(b);
            if is_string_block_struct(payload) {
                return Py::Str(Self::string_of(payload));
            }
        }
        if count == 1 {
            return self.decode_record(addr, esize, depth + 1);
        }
        Py::List((0..count).map(|i| self.decode_record(addr + i * esize, esize, depth + 1)).collect())
    }

    fn decode_record(&mut self, base: usize, size: usize, depth: usize) -> Py {
        let mut out = Py::dict();
        out.set("$offset", format!("0x{base:X}"));
        out.set("$size", size);
        let mut off = 0;
        while off + 4 <= size {
            let arr = if off + 8 <= size { self.array_descriptor(base, off) } else { None };
            let key = format!("+0x{off:02X}");
            if let Some((target, count, esize)) = arr {
                let items = self.decode_block(target, count, esize, depth + 1);
                let mut d = Py::dict();
                d.set("$array", format!("0x{target:X}"));
                d.set("count", count);
                d.set("element_size", esize);
                d.set("items", items);
                out.set(&key, d);
                off += 8;
                continue;
            }
            let Some(v) = self.u32((base + off) as i64) else { break };
            let field = base + off;
            if let Some(target) = self.target(field, v) {
                let payload = self.payload(&self.blocks[&target]);
                let mut d = Py::dict();
                if is_string_block_struct(payload) {
                    d.set("$string", Self::string_of(payload));
                    d.set("$offset", format!("0x{target:X}"));
                } else {
                    d.set("$ref", format!("0x{target:X}"));
                    d.set("$size", payload.len());
                    d.set("$preview", payload[..payload.len().min(32)].iter().map(|b| format!("{b:02x}")).collect::<String>());
                }
                out.set(&key, d);
            } else {
                let f = f32::from_bits(v) as f64;
                let mut e = Py::dict();
                e.set("u32", v);
                if f.is_finite() && f.abs() > 1e-8 && f.abs() < 1e12 {
                    e.set("f32", f);
                }
                if v < 0x10000 {
                    e.set("u16", v & 0xFFFF);
                }
                out.set(&key, e);
            }
            off += 4;
        }
        out
    }

    pub fn decode(mut self) -> Result<Py, String> {
        self.decode_mut()
    }

    /// `decode()` without consuming the decoder.
    pub fn decode_mut(&mut self) -> Result<Py, String> {
        self.seen.clear();
        let d: &[u8] = &self.data.clone();
        if d.len() < 0x28 {
            return Err("unpack_from requires a buffer of at least 40 bytes".into());
        }
        let rd = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
        let root_count = rd(0x20) as usize;
        let root_ptr = rd(0x24);
        let root_addr = self.target(0x24, root_ptr);
        let mut out = Py::dict();
        out.set("format", "BXON");
        out.set("type", type_name(d));
        out.set("version", rd(4));
        out.set("type_hash", format!("0x{:08X}", rd(8)));
        out.set("raw_size", d.len());
        out.set("blocks", self.blocks.len());
        out.set("root", Py::Null);
        if let Some(addr) = root_addr {
            let size = self.payload(&self.blocks[&addr]).len();
            let esize = if root_count != 0 && size % root_count == 0 { size / root_count } else { size };
            let root = self.decode_block(addr, root_count.max(1), esize, 0);
            out.set("root", root);
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// writer side: tools/bxon.py encode_utf16 + Bxon.rebuild
// ---------------------------------------------------------------------------

/// Python `int(text, 16)`: surrounding whitespace, a sign, an optional `0x`, single underscores between digits.
pub fn py_int16(t: &str) -> Option<i64> {
    let t = t.trim();
    let (neg, body) = match t.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let body = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")).map(|b| b.strip_prefix('_').unwrap_or(b)).unwrap_or(body);
    if body.is_empty() || body.starts_with('_') || body.ends_with('_') || body.contains("__") {
        return None;
    }
    let digits = body.replace('_', "");
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = i64::from_str_radix(&digits, 16).ok()?;
    Some(if neg { -v } else { v })
}

/// Python `chr(v)` as a code point (surrogates allowed), None where `chr` raises.
pub fn py_chr(v: i64) -> Option<u32> {
    (0..=0x10FFFF).contains(&v).then_some(v as u32)
}

/// `str.encode("utf-16-le", "surrogatepass")` of code points (lone surrogates written as they are).
pub fn encode_cps(cps: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(cps.len() * 2);
    for &c in cps {
        if c >= 0x10000 {
            let v = c - 0x10000;
            out.extend_from_slice(&((0xD800 + (v >> 10)) as u16).to_le_bytes());
            out.extend_from_slice(&((0xDC00 + (v & 0x3FF)) as u16).to_le_bytes());
        } else {
            out.extend_from_slice(&(c as u16).to_le_bytes());
        }
    }
    out
}

/// `bytes.decode("utf-16-le", "surrogatepass")` to code points (pairs joined, lone surrogates kept).
pub fn decode_cps(b: &[u8]) -> Vec<u32> {
    let u = u16s(b);
    let mut out = Vec::with_capacity(u.len());
    let mut i = 0;
    while i < u.len() {
        let c = u[i] as u32;
        if (0xD800..0xDC00).contains(&c) && i + 1 < u.len() && (0xDC00..0xE000).contains(&(u[i + 1] as u32)) {
            out.push(0x10000 + ((c - 0xD800) << 10) + (u[i + 1] as u32 - 0xDC00));
            i += 2;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// `bxon.encode_utf16`: the legacy tag dialect back to UTF-16LE (unknown tags stay text).
pub fn encode_utf16(text: &str) -> Vec<u8> {
    let t: Vec<char> = text.chars().collect();
    let n = t.len();
    let mut out: Vec<u32> = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        if t[i] == '{'
            && let Some(end) = (i..n).find(|&k| t[k] == '}') {
                let tag: String = t[i + 1..end].iter().collect();
                let mut handled: Option<Vec<u32>> = None;
                if let Some(body) = tag.strip_prefix("ruby:") {
                    if let Some((a, b)) = body.split_once('|') {
                        let mut v = vec![1];
                        v.extend(a.chars().map(|c| c as u32));
                        v.push(2);
                        v.extend(b.chars().map(|c| c as u32));
                        v.push(3);
                        handled = Some(v);
                    }
                } else if let Some(h) = tag.strip_prefix("v:") {
                    if let Some(c) = py_int16(h).and_then(py_chr) {
                        handled = Some(vec![4, c]);
                    }
                } else if tag == "CR" {
                    handled = Some(vec![0x0D]);
                } else if tag == "PAGE" {
                    handled = Some(vec![0x1F]);
                } else if tag.starts_with('c') && tag.chars().count() == 3
                    && let Some(c) = py_int16(&tag[1..]).and_then(py_chr) {
                        handled = Some(vec![c]);
                    }
                if let Some(v) = handled {
                    out.extend(v);
                    i = end + 1;
                    continue;
                }
            }
        out.push(t[i] as u32);
        i += 1;
    }
    encode_cps(&out)
}

impl Bxon<'_> {
    /// `Bxon.rebuild` with the replacements already encoded (`raw` = `encode_utf16(text)`), in the order given.
    /// Returns the new bytes and the skipped strings (offset, reason).
    pub fn rebuild_raw(&self, replacements: &[(usize, Vec<u8>)]) -> (Vec<u8>, Vec<(usize, String)>) {
        fn release(free: &mut Vec<(usize, usize)>, start: usize, size: usize) {
            if size >= 4 {
                free.push((start, size));
            }
        }
        let mut out = self.data.to_vec();
        let by_off: HashMap<usize, &BxonString> = self.strings.iter().map(|s| (s.offset, s)).collect();
        let mut skipped = vec![];
        let mut free: Vec<(usize, usize)> = vec![];
        let mut moved: Vec<(&BxonString, Vec<u8>)> = vec![];
        for (off, raw) in replacements {
            let Some(s) = by_off.get(off) else {
                skipped.push((*off, "not a string in this file".to_string()));
                continue;
            };
            let at_eof = off + s.capacity == self.data.len();
            let mut payload = raw.clone();
            payload.extend_from_slice(b"\0\0");
            if !at_eof {
                while payload.len() % 4 != 0 {
                    payload.push(b'@');
                }
            }
            if payload.len() > s.capacity && s.refs.is_empty() {
                skipped.push((*off, "too long for slot and no reference known".to_string()));
                continue;
            }
            if payload.len() <= s.capacity {
                let (o, l, c) = (*off, payload.len(), s.capacity);
                out[o..o + l].copy_from_slice(&payload);
                out[o + l..o + c].fill(b'@');
                if c - l >= 8 {
                    out[o + l..o + l + 4].copy_from_slice(MARK);
                    release(&mut free, o + l + 4, c - l - 4);
                }
                continue;
            }
            while payload.len() % 4 != 0 {
                payload.push(b'@');
            }
            moved.push((s, payload));
        }
        moved.sort_by_key(|m| std::cmp::Reverse(m.1.len()));
        let mut placed: HashMap<Vec<u8>, usize> = HashMap::new();
        for (s, payload) in &moved {
            let new_off = match placed.get(payload) {
                Some(&o) => o,
                None => {
                    // min(fit, key=size): the first of the smallest
                    let mut best: Option<usize> = None;
                    for (k, f) in free.iter().enumerate() {
                        if f.1 >= payload.len() && best.is_none_or(|b| f.1 < free[b].1) {
                            best = Some(k);
                        }
                    }
                    let o = if let Some(k) = best {
                        let (start, size) = free.remove(k);
                        let rest = size - payload.len();
                        out[start..start + payload.len()].copy_from_slice(payload);
                        out[start + payload.len()..start + size].fill(b'@');
                        if rest >= 8 {
                            out[start + payload.len()..start + payload.len() + 4].copy_from_slice(MARK);
                            release(&mut free, start + payload.len() + 4, rest - 4);
                        }
                        start
                    } else {
                        while out.len() % 4 != 0 {
                            out.push(b'@');
                        }
                        out.extend_from_slice(MARK);
                        let o = out.len();
                        out.extend_from_slice(payload);
                        o
                    };
                    placed.insert(payload.clone(), o);
                    o
                }
            };
            for &r in &s.refs {
                out[r..r + 4].copy_from_slice(&((new_off as u64).wrapping_sub(r as u64) as u32).to_le_bytes());
            }
        }
        (out, skipped)
    }
}
