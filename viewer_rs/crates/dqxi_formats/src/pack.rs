//! DQXI PACK / PACA archives. Port of `tools/pack.py` (parse; rebuilding follows with the
//! editing port).
//!
//! PACK (little endian): "PACK", u32 total, u16 version, u16 BOM, u16 count, u16 header size,
//! u32 unknown, u32 hash, u32[count] entry offsets, u32[count*2] name hashes; each entry:
//! u16 header size, u16 flags, u32 data size, NUL-padded name, data.
//! PACA = "PACA" + u32 decompressed size + BLZ-compressed rest of the PACK.

use crate::blz;
use crate::merge::Clash;

#[derive(Clone, Debug)]
pub struct PackEntry {
    pub name: String,
    pub flags: u16,
    pub header_size: u16,
    pub align: u32,
    pub payload_offset: usize,
    pub size: usize,
}

pub struct Pack {
    pub compressed: bool,
    /// the parsed (decompressed) pack
    pub raw: Vec<u8>,
    pub entries: Vec<PackEntry>,
}

/// Python's `bytes.decode("ascii", "replace")`: every byte >= 0x80 becomes U+FFFD.
pub fn ascii_replace(b: &[u8]) -> String {
    b.iter().map(|&c| if c < 0x80 { c as char } else { '\u{FFFD}' }).collect()
}

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

impl Pack {
    pub fn is_pack(data: &[u8]) -> bool {
        data.len() >= 4 && (&data[..4] == b"PACK" || &data[..4] == b"PACA")
    }

    pub fn parse(data: &[u8]) -> Result<Pack, String> {
        if data.len() < 0x18 {
            return Err("not a pack".into());
        }
        let compressed = &data[..4] == b"PACA";
        let raw = if compressed {
            blz::decompress(data).map_err(|e| e.to_string())?
        } else if &data[..4] == b"PACK" {
            data.to_vec()
        } else {
            return Err("not a pack".into());
        };
        let d = &raw;
        let total = u32le(d, 4) as usize;
        let count = u16le(d, 0x0C) as usize;
        let offs: Vec<usize> = (0..count).map(|i| u32le(d, 0x18 + 4 * i) as usize).collect();
        let mut entries = Vec::with_capacity(count);
        for (i, &off) in offs.iter().enumerate() {
            let esize = u16le(d, off) as usize;
            let flags = u16le(d, off + 2);
            let dsize = u32le(d, off + 4) as usize;
            let raw_h = &d[off..off + esize];
            let name_bytes = raw_h.get(8..).unwrap_or(&[]);
            let name_end = name_bytes.iter().position(|&b| b == 0).unwrap_or(name_bytes.len());
            let name = ascii_replace(&name_bytes[..name_end]);
            let pld_start = off + esize;
            let nxt = if i + 1 < count { offs[i + 1] } else { total };
            let pld_bytes = nxt as isize - pld_start as isize;
            let mut align = 4;
            if dsize > 0 && pld_bytes >= dsize as isize {
                for a in [128, 64, 32, 16, 8] {
                    if pld_start % a == 0 {
                        align = a as u32;
                        break;
                    }
                }
            }
            // Python slices clamp at the end of the buffer
            let size = dsize.min(d.len().saturating_sub(pld_start));
            entries.push(PackEntry { name, flags, header_size: esize as u16, align, payload_offset: pld_start, size });
        }
        Ok(Pack { compressed, raw, entries })
    }

    pub fn data(&self, e: &PackEntry) -> &[u8] {
        &self.raw[e.payload_offset..e.payload_offset + e.size]
    }

    /// Every member's data, in order (for `relayout`).
    pub fn datas(&self) -> Vec<Vec<u8>> {
        self.entries.iter().map(|e| self.data(e).to_vec()).collect()
    }

    /// `Pack._build_relayout`: the members laid out afresh, each payload keeping its retail alignment
    /// (up to 0x80; the GPU reads textures and layouts in place). The decompressed stream of a PACA keeps
    /// the "PACA" magic in its own header.
    pub fn relayout(&self, datas: &[Vec<u8>]) -> Vec<u8> {
        self.relayout_with(datas, None, None)
    }

    /// `relayout` with replaced entry headers (renamed members) and name hashes.
    pub fn relayout_with(&self, datas: &[Vec<u8>], headers: Option<&[Vec<u8>]>, new_hashes: Option<&[u8]>) -> Vec<u8> {
        let d = &self.raw;
        let count = self.entries.len();
        let mut hsize = 0x18 + count * 12;
        while hsize % 4 != 0 {
            hsize += 1;
        }
        let mut body: Vec<u8> = Vec::new();
        let mut offs = Vec::with_capacity(count);
        for (i, (e, data)) in self.entries.iter().zip(datas).enumerate() {
            let raw_h = match headers {
                Some(h) => &h[i][..],
                None => &d[e.payload_offset - e.header_size as usize..e.payload_offset],
            };
            while (hsize + body.len() + raw_h.len()) % e.align as usize != 0 {
                body.push(0);
            }
            offs.push(hsize + body.len());
            let mut h = raw_h.to_vec();
            h[4..8].copy_from_slice(&(data.len() as u32).to_le_bytes());
            body.extend_from_slice(&h);
            body.extend_from_slice(data);
        }
        let total = hsize + body.len();
        let mut hdr: Vec<u8> = Vec::with_capacity(hsize);
        hdr.extend_from_slice(if self.compressed { b"PACA" } else { b"PACK" });
        hdr.extend_from_slice(&(total as u32).to_le_bytes());
        hdr.extend_from_slice(&d[8..12]);
        hdr.extend_from_slice(&(count as u16).to_le_bytes());
        hdr.extend_from_slice(&0x18u16.to_le_bytes());
        hdr.extend_from_slice(&d[16..24]);
        for o in &offs {
            hdr.extend_from_slice(&(*o as u32).to_le_bytes());
        }
        let hashes = new_hashes.unwrap_or(&d[0x18 + 4 * count..0x18 + 12 * count]);
        hdr.extend_from_slice(&hashes[..(8 * count).min(hashes.len())]);
        hdr.resize(hsize, 0);
        let old_total = u32le(d, 4) as usize;
        let tail = if old_total < d.len() { &d[old_total..] } else { &[][..] };
        let mut out = hdr;
        out.extend_from_slice(&body);
        out.extend_from_slice(tail);
        out
    }
}

/// The 64-bit FNV-1 hash PACK name tables use (`new_map.fnv1_64`).
pub fn fnv1_64(name: &str) -> u64 {
    name.bytes().fold(0xCBF2_9CE4_8422_2325u64, |h, c| h.wrapping_mul(0x0000_0100_0000_01B3) ^ c as u64)
}

/// `new_map.rename_members`: every member name with `old` replaced by `new` (same length), name hashes
/// rewritten, the pack laid out afresh (a PACA is recompressed).
pub fn rename_members(pack_bytes: &[u8], old: &str, new: &str) -> Result<Vec<u8>, String> {
    if old.len() != new.len() {
        return Err("the new level name must have the same length as the old one".into());
    }
    let p = Pack::parse(pack_bytes)?;
    let mut headers = Vec::with_capacity(p.entries.len());
    let mut hashes = Vec::with_capacity(8 * p.entries.len());
    for e in &p.entries {
        let name = e.name.replace(old, new);
        let mut raw = p.raw[e.payload_offset - e.header_size as usize..e.payload_offset].to_vec();
        let end = raw.iter().skip(8).position(|&b| b == 0).map(|i| i + 8).unwrap_or(raw.len());
        raw.splice(8..end, name.bytes());
        headers.push(raw);
        hashes.extend_from_slice(&fnv1_64(&name).to_le_bytes());
    }
    let plain = p.relayout_with(&p.datas(), Some(&headers), Some(&hashes));
    if p.compressed { compress_paca(&plain) } else { Ok(plain) }
}

/// Three-way merge of a game file: `edit` was made on `was`, the result is made on `now`. Archives merge
/// member by member (PACK and the UI's SARC) and members both sides changed by their content (`merge.rs`);
/// in `clash` what both sides changed, where the edit wins.
pub fn merge(was: &[u8], edit: &[u8], now: &[u8], clash: &mut Vec<Clash>) -> Result<Vec<u8>, String> {
    if edit == was || edit == now {
        return Ok(now.to_vec());
    }
    if now == was {
        return Ok(edit.to_vec());
    }
    if !(Pack::is_pack(was) && Pack::is_pack(edit) && Pack::is_pack(now)) {
        clash.push(Clash::new("the whole file"));
        return Ok(edit.to_vec());
    }
    let (w, e, n) = (Pack::parse(was)?, Pack::parse(edit)?, Pack::parse(now)?);
    let names = |p: &Pack| p.entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
    // the side that added or removed parts gives the list
    let base = if names(&e) == names(&w) {
        &n
    } else if names(&n) == names(&w) {
        &e
    } else {
        return Err("you and the new patch both changed its list of parts".into());
    };
    // the same name can be there twice: the k-th one belongs to the k-th one
    let get = |p: &Pack, name: &str, k: usize| p.entries.iter().filter(|x| x.name == name).nth(k).map(|x| p.data(x).to_vec());
    let mut datas = Vec::with_capacity(base.entries.len());
    for (i, entry) in base.entries.iter().enumerate() {
        let name = entry.name.as_str();
        let k = base.entries[..i].iter().filter(|x| x.name == name).count();
        datas.push(match (get(&w, name, k), get(&e, name, k), get(&n, name, k)) {
            (Some(a), Some(b), Some(c)) => merge_part(name, &a, &b, &c, clash)?,
            _ => base.data(entry).to_vec(),
        });
    }
    let plain = base.relayout(&datas);
    if base.compressed { compress_paca(&plain) } else { Ok(plain) }
}

fn merge_part(name: &str, was: &[u8], edit: &[u8], now: &[u8], clash: &mut Vec<Clash>) -> Result<Vec<u8>, String> {
    if edit == was || edit == now {
        return Ok(now.to_vec());
    }
    if now == was {
        return Ok(edit.to_vec());
    }
    let from = clash.len();
    if name.ends_with(".arc") {
        return Ok(merge_sarc(name, was, edit, now, clash).unwrap_or_else(|_| {
            clash.truncate(from);
            clash.push(Clash { file: name.into(), ..Clash::new("the whole file") });
            edit.to_vec()
        }));
    }
    let data = crate::merge::member(name, was, edit, now, clash).unwrap_or_else(|_| {
        clash.push(Clash::new("the whole file"));
        edit.to_vec()
    });
    for c in &mut clash[from..] {
        c.file = name.into();
    }
    Ok(data)
}

fn merge_sarc(arc: &str, was: &[u8], edit: &[u8], now: &[u8], clash: &mut Vec<Clash>) -> Result<Vec<u8>, String> {
    use crate::sarc::Sarc;
    let (w, e, n) = (Sarc::parse(was)?, Sarc::parse(edit)?, Sarc::parse(now)?);
    let get = |s: &Sarc<'_>, name: &str| s.nodes.iter().find(|x| x.name == name).map(|x| s.data(x).to_vec());
    if e.nodes.len() != n.nodes.len() || e.nodes.iter().any(|x| get(&n, &x.name).is_none()) {
        return Err(format!("the list of parts in {arc} changed"));
    }
    let mut mine: Vec<(String, Vec<u8>)> = Vec::new();
    for node in &e.nodes {
        let (a, b, c) = (get(&w, &node.name), e.data(node).to_vec(), get(&n, &node.name));
        if a.as_ref() == Some(&b) || c.as_ref() == Some(&b) {
            continue;
        }
        let data = match (&a, &c) {
            (Some(a), Some(c)) => merge_part(&node.name, a, &b, c, clash)?,
            _ => b,
        };
        mine.push((node.name.clone(), data));
    }
    let reps: Vec<(&str, &[u8])> = mine.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    crate::sarc::build_sarc(now, &reps)
}

/// `pack._compress_paca`: "PACA" + u32 size stay literal, then the BLZ stream (overlapping matches) of the rest.
pub fn compress_paca(uncompressed: &[u8]) -> Result<Vec<u8>, String> {
    let comp = blz::compress(&uncompressed[8..], true).ok_or("Data could not be compressed")?;
    let mut out = Vec::with_capacity(comp.len() + 8);
    out.extend_from_slice(b"PACA");
    out.extend_from_slice(&(uncompressed.len() as u32).to_le_bytes());
    out.extend_from_slice(&comp);
    if blz::decompress(&out).map_err(|e| e.to_string())? != uncompressed {
        return Err("PACA recompression does not decompress to the pack".into());
    }
    Ok(out)
}

/// `patch_asset.rebuild_pack`: `original` (a PACK or PACA file) with every member named `member`
/// replaced by `data`. Same size: patched in place (exact layout); another size: laid out afresh and
/// checked to parse back. A PACA is recompressed.
pub fn rebuild(original: &[u8], member: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    let p = Pack::parse(original)?;
    let hits: Vec<usize> = p.entries.iter().enumerate().filter(|(_, e)| e.name == member).map(|(i, _)| i).collect();
    if hits.is_empty() {
        return Err(format!("pack has no member {member:?}"));
    }
    if hits.iter().any(|&i| p.entries[i].size != data.len()) {
        let mut datas = p.datas();
        for &i in &hits {
            datas[i] = data.to_vec();
        }
        let plain = p.relayout(&datas);
        let built = if p.compressed { compress_paca(&plain)? } else { plain };
        let check = Pack::parse(&built)?;
        let same = check.entries.len() == p.entries.len()
            && check.entries.iter().zip(&p.entries).enumerate().all(|(i, (a, b))| a.name == b.name && check.data(a) == &datas[i][..]);
        if !same {
            return Err("rebuilt PACK does not parse back to the patched members".into());
        }
        return Ok(built);
    }
    let mut plain = p.raw.clone();
    for &i in &hits {
        let e = &p.entries[i];
        plain[e.payload_offset..e.payload_offset + data.len()].copy_from_slice(data);
    }
    if p.compressed {
        let built = compress_paca(&plain)?;
        if &built[..4] != b"PACA" {
            return Err("recompressed pack lost its PACA magic".into());
        }
        Ok(built)
    } else {
        if plain.len() != original.len() {
            return Err(format!("patched PACK changed size ({} != {})", plain.len(), original.len()));
        }
        Ok(plain)
    }
}
