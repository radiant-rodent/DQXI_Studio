//! Nintendo SARC archives (DQXI UI layouts). Port of the toolkit's `dq11tool/darc.py` `Sarc`
//! (read side).

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

#[derive(Clone, Debug)]
pub struct SarcNode {
    pub hash: u32,
    pub attrs: u32,
    pub start: u32,
    pub end: u32,
    pub name: String,
}

pub struct Sarc<'a> {
    pub raw: &'a [u8],
    pub data_offset: u32,
    pub nodes: Vec<SarcNode>,
}

impl<'a> Sarc<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Sarc<'a>, String> {
        if data.len() < 0x14 || &data[..4] != b"SARC" {
            return Err("not SARC".into());
        }
        let hsize = u16le(data, 4) as usize;
        if u16le(data, 6) != 0xFEFF {
            return Err("big-endian SARC not supported".into());
        }
        let doff = u32le(data, 0x0C);
        let p = hsize;
        if data.get(p..p + 4) != Some(b"SFAT") {
            return Err("missing SFAT".into());
        }
        let fh = u16le(data, p + 4) as usize;
        let count = u16le(data, p + 6) as usize;
        let nodes_off = p + fh;
        let sfnt = nodes_off + count * 16;
        let names_off = sfnt + u16le(data, sfnt + 4) as usize;
        let mut nodes = Vec::with_capacity(count);
        for i in 0..count {
            let o = nodes_off + i * 16;
            let attrs = u32le(data, o + 4);
            let mut name = String::new();
            if attrs & 0x0100_0000 != 0 {
                let no = names_off + (attrs & 0xFFFF) as usize * 4;
                let end = data[no..].iter().position(|&b| b == 0).ok_or("unterminated SARC name")? + no;
                name = String::from_utf8_lossy(&data[no..end]).into_owned();
            }
            nodes.push(SarcNode { hash: u32le(data, o), attrs, start: u32le(data, o + 8), end: u32le(data, o + 12), name });
        }
        Ok(Sarc { raw: data, data_offset: doff, nodes })
    }

    pub fn data(&self, n: &SarcNode) -> &'a [u8] {
        let (s, e) = ((self.data_offset + n.start) as usize, (self.data_offset + n.end) as usize);
        &self.raw[s.min(self.raw.len())..e.min(self.raw.len())]
    }
}

// ---------------------------------------------------------------------------------------------- writer (RP3c)
// Port of `build_sarc` / `replace_member` in tools/sarc_tool.py.

const DEFAULT_HASH_KEY: u32 = 0x65;

/// `_member_alignment`: textures / fonts / models 0x80, else the largest power of two up to 0x80 of the old offset.
fn member_alignment(abs_offset: usize, name: &str) -> usize {
    let l = name.to_lowercase();
    if [".bflim", ".bclim", ".bffnt", ".bcfnt", ".bch", ".bcres"].iter().any(|e| l.ends_with(e)) {
        return 0x80;
    }
    let mut align = 4;
    while align < 0x80 && abs_offset % (align * 2) == 0 {
        align *= 2;
    }
    align
}

/// `build_sarc`: rebuild with the named members replaced (names compared case-insensitively), original node order,
/// hashes and names; each member keeps its old alignment.
pub fn build_sarc(raw: &[u8], replacements: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    let reps: Vec<(String, &[u8])> = replacements.iter().map(|(k, v)| (k.to_lowercase(), *v)).collect();
    let arc = Sarc::parse(raw)?;
    let hsize = u16le(raw, 4) as usize;
    if !(0x14..=raw.len()).contains(&hsize) {
        return Err(format!("unsupported SARC header size 0x{hsize:X}"));
    }
    let mut names: Vec<u8> = vec![];
    let mut attrs = vec![];
    for n in &arc.nodes {
        if n.attrs & 0x0100_0000 != 0 || !n.name.is_empty() {
            let off = names.len();
            names.extend_from_slice(n.name.as_bytes());
            names.push(0);
            while names.len() % 4 != 0 {
                names.push(0);
            }
            attrs.push((n.attrs & 0xFF00_0000) | (off / 4) as u32);
        } else {
            attrs.push(n.attrs & 0xFF00_0000);
        }
    }
    let mut sfat = b"SFAT".to_vec();
    sfat.extend_from_slice(&0x0Cu16.to_le_bytes());
    sfat.extend_from_slice(&(arc.nodes.len() as u16).to_le_bytes());
    sfat.extend_from_slice(&DEFAULT_HASH_KEY.to_le_bytes());
    let mut entries = vec![];
    let mut body: Vec<u8> = vec![];
    for (n, attr) in arc.nodes.iter().zip(&attrs) {
        // a later duplicate key wins, like a dict built from the list
        let payload = reps.iter().rev().find(|(k, _)| *k == n.name.to_lowercase()).map(|(_, v)| *v).unwrap_or_else(|| arc.data(n));
        let align = member_alignment((arc.data_offset + n.start) as usize, &n.name);
        while body.len() % align != 0 {
            body.push(0);
        }
        let start = body.len();
        body.extend_from_slice(payload);
        for v in [n.hash, *attr, start as u32, body.len() as u32] {
            entries.extend_from_slice(&v.to_le_bytes());
        }
    }
    let mut sfnt = b"SFNT".to_vec();
    sfnt.extend_from_slice(&0x08u16.to_le_bytes());
    sfnt.extend_from_slice(&0u16.to_le_bytes());
    sfnt.extend_from_slice(&names);
    let head_end = hsize + sfat.len() + entries.len() + sfnt.len();
    let data_offset = (head_end + 0x7F) & !0x7F;
    let mut out = raw[..hsize].to_vec();
    out[8..12].copy_from_slice(&((data_offset + body.len()) as u32).to_le_bytes());
    out[0x0C..0x10].copy_from_slice(&(data_offset as u32).to_le_bytes());
    out.extend_from_slice(&sfat);
    out.extend_from_slice(&entries);
    out.extend_from_slice(&sfnt);
    out.resize(data_offset, 0);
    out.extend_from_slice(&body);
    Ok(out)
}

/// `replace_member`: same size -> byte copy at the node's offset; else `build_sarc`.
pub fn replace_member(raw: &[u8], name: &str, payload: &[u8]) -> Result<Vec<u8>, String> {
    let arc = Sarc::parse(raw)?;
    let lname = name.to_lowercase();
    let Some(n) = arc.nodes.iter().find(|n| n.name.to_lowercase() == lname) else {
        let first: Vec<&str> = arc.nodes.iter().take(20).map(|n| n.name.as_str()).collect();
        return Err(format!("KeyError: \"no member {}; first members: {}\"", crate::bxon_grow::py_repr_str(name), first.join(", ")));
    };
    let (s, e) = ((arc.data_offset + n.start) as usize, (arc.data_offset + n.end) as usize);
    if payload.len() == e - s {
        let mut out = raw.to_vec();
        out[s..e].copy_from_slice(payload);
        return Ok(out);
    }
    build_sarc(raw, &[(name, payload)])
}
