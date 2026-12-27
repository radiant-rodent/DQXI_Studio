//! Text banks: port of `tools/text_tool.py` (dump, edit and rebuild every player-visible text bank) and the
//! structure writer of `tools/npc_ie_edit.py` (`dump_char`, `rebuild_char`, `apply`), which `save-mod` runs for
//! NPC banks whose conversations were restructured in the Level Editor.
//!
//! Strings are UTF-16LE inside BXON files; the editable form uses tags (`{ruby:base|reading}`, `{PLAYER}`,
//! `{CR}`, `{PAGE}`, ...). Raw strings are handled as code points (`Vec<u32>`) so lone surrogates survive like
//! Python's `surrogatepass`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::bxon::{decode_cps, decode_utf16, encode_cps, encode_utf16, py_chr, py_int16, Bxon, StructDecoder};
use crate::bxon_grow::py_repr_str;
use crate::json::{self, Py};

const MARK: &[u8; 4] = b"&&&&";

/// type name -> (category, font, textbox width in px, lines per box, what it is)
pub const KINDS: [(&str, &str, &str, i64, i64, &str); 18] = [
    ("CharacterIEData", "NPC dialogue", "3D14", 321, 3, "NPC and book talk lines"),
    ("TalkPartyContent2", "Party chat", "3D14", 321, 3, "party chat utterances"),
    ("TextBlock", "Script messages", "3D14", 321, 3, "scripted / cutscene messages"),
    ("BattleText", "Battle text", "3D14", 321, 3, "battle messages and action names"),
    ("UIText", "UI text", "3D12", 300, 2, "menu labels and help text"),
    ("UIMessage", "Menu messages", "3D12", 300, 2, "shop, church, inn, system messages"),
    ("UIStoryFlagRelation", "Story summaries", "3D12", 300, 3, "story guide / recap text"),
    ("ChurchMsg", "Church messages", "3D14", 321, 3, "priest talk"),
    ("ShopMsg", "Shop messages", "3D14", 321, 3, "shop keeper talk"),
    ("InnMsg", "Inn messages", "3D14", 321, 3, "inn keeper talk"),
    ("BankMsg", "Bank messages", "3D14", 321, 3, "bank teller talk"),
    ("CasinoMsg", "Casino messages", "3D14", 321, 3, "casino dealer talk"),
    ("SavePointMsg", "Save point messages", "3D14", 321, 3, "save point talk"),
    ("JewelShopMsg", "Jewel shop messages", "3D14", 321, 3, "jewellery shop talk"),
    ("SerenHintMessage", "Serena hints", "3D14", 321, 3, "Serena's hint messages"),
    ("ItemFailureMessage", "Item failure messages", "3D14", 321, 3, "'can't use that here'"),
    ("CreditTextData", "Credits", "credit2D", 400, 30, "staff roll"),
    ("DummyPlayerMessage", "Dummy player messages", "3D12", 300, 2, "placeholder player messages"),
];

fn kind_info(kind: &str) -> Option<&'static (&'static str, &'static str, &'static str, i64, i64, &'static str)> {
    KINDS.iter().find(|k| k.0 == kind)
}

pub fn is_text_kind(kind: &str) -> bool {
    kind_info(kind).is_some()
}

// ---------------------------------------------------------------------------------------------- codec

const ARG_NAMES: [(u32, &str); 15] = [
    (0x1, "PLAYER"),
    (0x2, "NAME"),
    (0x3, "TARGET"),
    (0x4, "PARTY3"),
    (0x5, "ITEM"),
    (0x6, "ITEM2"),
    (0x7, "ITEM3"),
    (0x8, "NUMBER"),
    (0x9, "NUMBER2"),
    (0xA, "NUMBER3"),
    (0xB, "NUMBER4"),
    (0xC, "NUMBER5"),
    (0xD, "NUMBER6"),
    (0xE, "NUMBER7"),
    (0xF, "NUMBER8"),
];
const FORMAT_CODES: [u32; 2] = [0x64, 0x66];

fn push_cp(out: &mut String, c: u32) {
    out.push(char::from_u32(c).unwrap_or('\u{FFFD}'));
}

/// `game_string`: raw game string (code points) -> editable tags.
pub fn game_string(s: &[u32]) -> String {
    let n = s.len();
    let find = |c: u32, from: usize| (from..n).find(|&i| s[i] == c);
    let mut out = String::with_capacity(n + 8);
    let mut i = 0;
    while i < n {
        let ch = s[i];
        if ch == 1
            && let Some(j) = find(2, i + 1)
                && let Some(k) = find(3, j + 1) {
                    out.push_str("{ruby:");
                    s[i + 1..j].iter().for_each(|&c| push_cp(&mut out, c));
                    out.push('|');
                    s[j + 1..k].iter().for_each(|&c| push_cp(&mut out, c));
                    out.push('}');
                    i = k + 1;
                    continue;
                }
        if ch == 4 && i + 1 < n {
            let slot = s[i + 1];
            if let Some((_, name)) = ARG_NAMES.iter().find(|a| a.0 == slot) {
                out.push('{');
                out.push_str(name);
                out.push('}');
            } else if FORMAT_CODES.contains(&slot) {
                out.push_str(&format!("{{FMT:{slot:02X}}}"));
            } else {
                out.push_str(&format!("{{v:{slot:X}}}"));
            }
            i += 2;
            continue;
        }
        match ch {
            0x7B => out.push_str("{{"),
            0x7D => out.push_str("}}"),
            0x0D => out.push_str("{CR}"),
            0x1F => out.push_str("{PAGE}"),
            c if c < 0x20 && c != 0x0A => out.push_str(&format!("{{c{c:02X}}}")),
            c => push_cp(&mut out, c),
        }
        i += 1;
    }
    out
}

/// Python `int(text, 16)` or the ValueError text.
fn int16(t: &str) -> Result<i64, String> {
    py_int16(t).ok_or_else(|| format!("invalid literal for int() with base 16: {}", py_repr_str(t)))
}

fn chr(v: i64) -> Result<u32, String> {
    py_chr(v).ok_or_else(|| "chr() arg not in range(0x110000)".to_string())
}

/// `game_raw`: editable tags -> raw game string; unknown tags are an error, not text.
pub fn game_raw(tagged: &str) -> Result<Vec<u32>, String> {
    let t: Vec<char> = tagged.chars().collect();
    let n = t.len();
    let mut out: Vec<u32> = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        if t[i] == '{' && i + 1 < n && t[i + 1] == '{' {
            out.push('{' as u32);
            i += 2;
            continue;
        }
        if t[i] == '}' && i + 1 < n && t[i + 1] == '}' {
            out.push('}' as u32);
            i += 2;
            continue;
        }
        if t[i] == '{'
            && let Some(end) = (i..n).find(|&k| t[k] == '}') {
                let tag: String = t[i + 1..end].iter().collect();
                i = end + 1;
                if let Some(body) = tag.strip_prefix("ruby:") {
                    let Some((base, reading)) = body.split_once('|') else {
                        return Err(format!("bad ruby tag {{{tag}}} (use {{ruby:base|reading}})"));
                    };
                    out.push(1);
                    out.extend(base.chars().map(|c| c as u32));
                    out.push(2);
                    out.extend(reading.chars().map(|c| c as u32));
                    out.push(3);
                    continue;
                }
                if let Some(h) = tag.strip_prefix("v:") {
                    let slot = int16(h)?;
                    out.extend([4, chr(slot)?]);
                    continue;
                }
                if let Some(h) = tag.strip_prefix("FMT:") {
                    let slot = int16(h)?;
                    if !(0..=u32::MAX as i64).contains(&slot) || !FORMAT_CODES.contains(&(slot as u32)) {
                        return Err(format!("unknown format code {{{tag}}}"));
                    }
                    out.extend([4, slot as u32]);
                    continue;
                }
                if let Some((slot, _)) = ARG_NAMES.iter().find(|a| a.1 == tag) {
                    out.extend([4, *slot]);
                    continue;
                }
                if tag == "CR" {
                    out.push(0x0D);
                    continue;
                }
                if tag == "PAGE" {
                    out.push(0x1F);
                    continue;
                }
                if tag.chars().count() == 3 && tag.starts_with('c') {
                    out.push(chr(int16(&tag[1..])?)?);
                    continue;
                }
                let names: Vec<&str> = ARG_NAMES.iter().map(|a| a.1).collect();
                return Err(format!(
                    "unknown tag {{{tag}}} (known: ruby:, v:N, {}, FMT:64/66, CR, PAGE, cXX; write {{ }} for a literal brace)",
                    names.join(", ")
                ));
            }
        out.push(t[i] as u32);
        i += 1;
    }
    Ok(out)
}

/// `game_bytes`: tags -> UTF-16LE (surrogatepass).
pub fn game_bytes(tagged: &str) -> Result<Vec<u8>, String> {
    Ok(encode_cps(&game_raw(tagged)?))
}

fn repr_cps(s: &[u32]) -> String {
    let mut t = String::new();
    s.iter().for_each(|&c| push_cp(&mut t, c));
    py_repr_str(&t)
}

/// `check_codec`: Err if `s` cannot survive tags -> raw -> tags.
pub fn check_codec(s: &[u32]) -> Result<(), String> {
    let tagged = game_string(s);
    let back = game_raw(&tagged)?;
    if back != s {
        return Err(format!("codec is not reversible for {}", repr_cps(s)));
    }
    if game_string(&back) != tagged {
        return Err(format!("codec is not stable for {}", repr_cps(s)));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------- structure

fn u32_at(d: &[u8], pos: usize) -> Result<u32, String> {
    d.get(pos..pos + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| format!("unpack_from requires a buffer of at least {} bytes", pos + 4))
}

/// Self-relative pointer at `pos` (0 means null).
fn rel(d: &[u8], pos: usize) -> Result<Option<usize>, String> {
    let v = u32_at(d, pos)?;
    Ok((v != 0).then(|| ((pos as u64 + v as u64) & 0xFFFF_FFFF) as usize))
}

fn find(d: &[u8], pat: &[u8], from: usize) -> Option<usize> {
    if from > d.len() {
        return None;
    }
    d[from..].windows(pat.len()).position(|w| w == pat).map(|p| p + from)
}

/// The variants of the talk at `talk`: (count, offset). None when it has none, or when its record is damaged and
/// points out of the file: World Tree Translation 1.1 has two of those (r010, characters 138 and 150).
pub(crate) fn talk_variants(d: &[u8], talk: usize) -> Result<Option<(usize, usize)>, String> {
    let n = u32_at(d, talk)? as usize;
    Ok(rel(d, talk + 4)?.filter(|at| n > 0 && at.saturating_add(n.saturating_mul(12)) <= d.len()).map(|at| (n, at)))
}

/// End offset of the block that starts at `start`.
pub fn block_end(d: &[u8], start: usize) -> usize {
    find(d, MARK, start).unwrap_or(d.len())
}

/// UTF-16 string stored at `pos`, decoded to tags (no NUL).
pub fn cstr(d: &[u8], pos: Option<usize>) -> String {
    let Some(pos) = pos else { return String::new() };
    if pos + 2 > d.len() {
        return String::new();
    }
    let mut end = pos;
    while end + 2 <= d.len() && d[end..end + 2] != [0, 0] {
        end += 2;
    }
    game_string(&decode_cps(&d[pos..end]))
}

#[derive(Clone, Debug)]
pub struct Found {
    pub location: String,
    pub pointer: usize,
    pub role: &'static str,
    pub speaker: String,
}

type FoundMap = HashMap<usize, Vec<Found>>;

fn walk_lines(d: &[u8], count: u32, root: usize, label: &str) -> Result<FoundMap, String> {
    let mut found = FoundMap::new();
    for line in 0..count.min(0x10000) as usize {
        let rec = root + 28 * line;
        if rec + 28 > d.len() {
            break;
        }
        let location = format!("{label}/line[{line}]");
        let speaker_ptr = rel(d, rec + 0x10)?;
        let text_ptr = rel(d, rec + 0x14)?;
        let speaker = cstr(d, speaker_ptr);
        if let Some(t) = text_ptr {
            found.entry(t).or_default().push(Found { location: location.clone(), pointer: rec + 0x14, role: "text", speaker: speaker.clone() });
        }
        if let Some(s) = speaker_ptr {
            found.entry(s).or_default().push(Found { location, pointer: rec + 0x10, role: "speaker", speaker });
        }
    }
    Ok(found)
}

fn root_of(d: &[u8]) -> Result<(u32, usize), String> {
    Ok((u32_at(d, 0x20)?, 0x24 + u32_at(d, 0x24)? as usize))
}

/// Adds the places of one more list. The exported location of a text is the last list that uses it (`all` = false);
/// with `all` every place is kept.
fn join(found: &mut FoundMap, more: FoundMap, all: bool) {
    if all {
        for (at, places) in more {
            found.entry(at).or_default().extend(places);
        }
    } else {
        found.extend(more);
    }
}

fn walk_text_block(d: &[u8], all: bool) -> Result<FoundMap, String> {
    let mut found = FoundMap::new();
    let (count, root) = root_of(d)?;
    for i in 0..count.min(0x10000) as usize {
        let row = root + 12 * i;
        if row + 8 > d.len() {
            break;
        }
        let n = u32_at(d, row)?;
        let lines = rel(d, row + 4)?;
        let Some(lines) = lines else { continue };
        if n == 0 || n > 0x10000 {
            continue;
        }
        join(&mut found, walk_lines(d, n, lines, &format!("block[{i}]"))?, all);
    }
    Ok(found)
}

fn walk_party(d: &[u8]) -> Result<FoundMap, String> {
    let mut found = FoundMap::new();
    let (count, root) = root_of(d)?;
    for i in 0..count.min(0x10000) as usize {
        let row = root + 12 * i;
        if row + 8 > d.len() {
            break;
        }
        let n = u32_at(d, row)?;
        let arr = rel(d, row + 4)?;
        let Some(arr) = arr else { continue };
        if n == 0 || n > 0x10000 {
            continue;
        }
        for j in 0..n as usize {
            let pos = arr + 4 * j;
            if pos + 4 > d.len() {
                break;
            }
            if let Some(t) = rel(d, pos)? {
                found.entry(t).or_default().push(Found { location: format!("utterance[{i}]/part[{j}]"), pointer: pos, role: "text", speaker: String::new() });
            }
        }
    }
    Ok(found)
}

fn walk_character_ie(d: &[u8], all: bool) -> Result<FoundMap, String> {
    let mut found = FoundMap::new();
    let (count, root) = root_of(d)?;
    for i in 0..count.min(0x1000) as usize {
        let entry = root + 24 * i;
        if entry + 16 > d.len() {
            break;
        }
        // short lines without a conversation (what a passer-by calls out): 12 bytes each, the text at +4
        if entry + 24 <= d.len()
            && let (n, Some(list)) = (u32_at(d, entry + 16)? as usize, rel(d, entry + 20)?)
            && n <= 0x1000
            && list + 12 * n <= d.len()
        {
            for k in 0..n {
                let pointer = list + 12 * k + 4;
                if let Some(at) = rel(d, pointer)? {
                    found.entry(at).or_default().push(Found { location: format!("talk[{i}]/call[{k}]"), pointer, role: "text", speaker: String::new() });
                }
            }
        }
        let talks_n = u32_at(d, entry + 8)?;
        let Some(talks) = rel(d, entry + 12)? else { continue };
        if talks_n == 0 {
            continue;
        }
        for t in 0..talks_n.min(0x1000) as usize {
            let talk = talks + 16 * t;
            let Some((variants_n, variants)) = talk_variants(d, talk)? else { continue };
            for v in 0..variants_n.min(0x1000) {
                let variant = variants + 12 * v;
                let lines_n = u32_at(d, variant)?;
                let Some(lines) = rel(d, variant + 4)? else { continue };
                if lines_n == 0 {
                    continue;
                }
                // the exported location leaves out `v`, so several lines can have the same one
                let label = if all { format!("talk[{i}]/variant[{t}]/part[{v}]") } else { format!("talk[{i}]/variant[{t}]") };
                join(&mut found, walk_lines(d, lines_n, lines, &label)?, all);
            }
        }
    }
    Ok(found)
}

fn walk_generic(d: &[u8], known: &HashSet<usize>) -> Result<FoundMap, String> {
    let mut found = FoundMap::new();
    let (count, root) = root_of(d)?;
    let mut count = count as usize;
    if count == 0 || count > 0x100000 || root >= d.len() {
        return Ok(found);
    }
    let end = block_end(d, root);
    let mut row_size = if end > root { (end - root) / count } else { 0 };
    if row_size == 0 || end - root != row_size * count || row_size % 4 != 0 {
        row_size = 4;
        count = count.min((d.len() - root) / 4);
    }
    for i in 0..count {
        let row = root + row_size * i;
        for off in (0..row_size).step_by(4) {
            let pos = row + off;
            if pos + 4 > d.len() {
                break;
            }
            let Some(target) = rel(d, pos)? else { continue };
            if known.contains(&target) {
                found.entry(target).or_default().push(Found { location: format!("row[{i}].{}", off / 4), pointer: pos, role: "text", speaker: String::new() });
                continue;
            }
            let block_stop = block_end(d, target);
            if !(target <= block_stop && block_stop <= d.len()) || (block_stop - target) % 4 != 0 {
                continue;
            }
            for (k, ptr) in (target..block_stop).step_by(4).enumerate() {
                if let Some(text_at) = rel(d, ptr)?
                    && known.contains(&text_at) {
                        found.entry(text_at).or_default().push(Found { location: format!("row[{i}].{}[{k}]", off / 4), pointer: ptr, role: "text", speaker: String::new() });
                    }
            }
        }
    }
    Ok(found)
}

/// `_walk_for_kind`: string offset -> where the engine points at it.
pub fn walk_for_kind(d: &[u8], kind: &str) -> Result<FoundMap, String> {
    walk(d, kind, false)
}

/// Every place of every text, each with a location of its own.
pub fn walk_every_place(d: &[u8], kind: &str) -> Result<FoundMap, String> {
    walk(d, kind, true)
}

fn walk(d: &[u8], kind: &str, all: bool) -> Result<FoundMap, String> {
    let known: HashSet<usize> = Bxon::parse(d)?.strings.iter().map(|s| s.offset).collect();
    match kind {
        "CharacterIEData" => walk_character_ie(d, all),
        "TextBlock" => walk_text_block(d, all),
        "TalkPartyContent2" => walk_party(d),
        _ => walk_generic(d, &known),
    }
}

/// target offset -> positions of the aligned words that point at it (self-relative).
fn pointer_sources(d: &[u8]) -> HashMap<usize, HashSet<usize>> {
    let mut out: HashMap<usize, HashSet<usize>> = HashMap::new();
    for (i, c) in d.chunks_exact(4).enumerate() {
        let v = u32::from_le_bytes(c.try_into().unwrap());
        if v != 0 {
            out.entry(((4 * i as u64 + v as u64) & 0xFFFF_FFFF) as usize).or_default().insert(4 * i);
        }
    }
    out
}

/// Offsets of every string a field of the decoded object graph points at.
fn struct_string_refs(d: &[u8]) -> HashSet<usize> {
    let mut out = HashSet::new();
    let Ok(dec) = StructDecoder::new(d) else { return out };
    let Ok(tree) = dec.decode() else { return out };
    let mut stack: Vec<&Py> = tree.get("root").into_iter().collect();
    while let Some(node) = stack.pop() {
        match node {
            Py::Dict(items) => {
                if let (Some(_), Some(off)) = (node.get("$string"), node.get("$offset")) {
                    let text = match off {
                        Py::Str(s) => s.clone(),
                        Py::Int(i) => i.to_string(),
                        _ => String::new(),
                    };
                    if let Some(v) = py_int16(&text) {
                        out.insert(v as usize);
                    }
                }
                stack.extend(items.iter().map(|(_, v)| v));
            }
            Py::List(v) => stack.extend(v.iter()),
            _ => {}
        }
    }
    out
}

fn slice(d: &[u8], a: usize, b: usize) -> &[u8] {
    &d[a.min(d.len())..b.min(d.len()).max(a.min(d.len()))]
}

/// Which name belongs to which line: (offset of the line's text, offset of the name on its tab). A line record keeps
/// the two next to each other; one text can be said by several people, and one name can stand over several lines.
pub fn line_names(d: &[u8], kind: &str) -> Result<Vec<(usize, usize)>, String> {
    let mut out = std::collections::BTreeSet::new();
    if !matches!(kind, "CharacterIEData" | "TextBlock") {
        return Ok(vec![]);
    }
    for (&at, places) in &walk_every_place(d, kind)? {
        for p in places.iter().filter(|p| p.location.contains("/line[")) {
            let pair = match p.role {
                "speaker" => rel(d, p.pointer + 4)?.map(|text| (text, at)),
                _ => rel(d, p.pointer - 4)?.map(|name| (at, name)),
            };
            out.extend(pair);
        }
    }
    Ok(out.into_iter().collect())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub offset: usize,
    pub location: String,
    pub role: &'static str,
    pub speaker: String,
    pub text: String,
}

/// `extract_entries`: every live string block of a bank. `base` is the retail file of a patched bank.
pub fn extract_entries(d: &[u8], kind: &str, base: Option<&[u8]>) -> Result<Vec<Entry>, String> {
    let bxon = Bxon::parse(d)?;
    let found = walk_for_kind(d, kind)?;
    let pointed = pointer_sources(d);
    let mut replaced: HashSet<usize> = HashSet::new();
    if let Some(base) = base {
        let then = pointer_sources(base);
        let empty = HashSet::new();
        for s in &bxon.strings {
            if found.contains_key(&s.offset) {
                continue;
            }
            let end = s.offset + s.raw.len() + 2;
            if slice(base, s.offset, end) != slice(d, s.offset, end) {
                continue;
            }
            let now_set = pointed.get(&s.offset).unwrap_or(&empty);
            if then.get(&s.offset).is_some_and(|t| t.iter().any(|p| !now_set.contains(p))) {
                replaced.insert(s.offset);
            }
        }
        if !replaced.is_empty() {
            for o in struct_string_refs(d) {
                replaced.remove(&o);
            }
        }
    }
    let mut entries = vec![];
    for s in &bxon.strings {
        if !found.contains_key(&s.offset) && (!pointed.contains_key(&s.offset) || replaced.contains(&s.offset)) {
            continue;
        }
        let raw = decode_cps(&s.raw);
        let places = found.get(&s.offset).map(|v| v.as_slice()).unwrap_or(&[]);
        let first = places.iter().find(|p| p.role == "text").or_else(|| places.iter().find(|p| p.role == "speaker"));
        let (role, speaker, location) = match first {
            Some(p) => (p.role, p.speaker.clone(), p.location.clone()),
            None => ("text", String::new(), format!("text@0x{:X}", s.offset)),
        };
        entries.push(Entry { offset: s.offset, location, role, speaker, text: game_string(&raw) });
    }
    entries.sort_by_key(|e| e.offset);
    Ok(entries)
}

// ---------------------------------------------------------------------------------------------- discovery

/// The retail file store of `tools/game_version.py` (`versions/original/version.json` + `versions/_store`).
pub struct Retail {
    root: PathBuf,
    files: HashMap<String, String>,
}

impl Retail {
    pub fn load(root: &Path) -> Retail {
        let mut files = HashMap::new();
        if let Ok(Py::Dict(items)) = json::load_file(&root.join("versions/original/version.json"))
            && let Some((_, Py::Dict(f))) = items.iter().find(|(k, _)| k == "files") {
                for (k, v) in f {
                    if let Py::Str(s) = v {
                        files.insert(k.clone(), s.clone());
                    }
                }
            }
        Retail { root: root.to_path_buf(), files }
    }

    /// `retail_base`: the retail bytes of `rel` (project-relative, `/`) when they differ from `data`.
    pub fn base(&self, rel: &str, data: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let Some(digest) = self.files.get(rel).filter(|d| !d.is_empty()) else { return Ok(None) };
        let p = self.root.join("versions/_store").join(&digest[..2.min(digest.len())]).join(digest);
        let base = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok((base != data).then_some(base))
    }
}

pub struct Bank {
    pub key: String,
    pub path: PathBuf,
    pub pack: String,
    pub member: String,
    pub kind: String,
    pub data: Vec<u8>,
    pub entries: Vec<Entry>,
}

fn scene_of(key: &str) -> String {
    let parts: Vec<&str> = key.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() > 1 { parts[parts.len() - 2].to_string() } else { parts.first().unwrap_or(&"").to_string() }
}

impl Bank {
    fn info(&self) -> &'static (&'static str, &'static str, &'static str, i64, i64, &'static str) {
        kind_info(&self.kind).expect("text bank kind")
    }

    pub fn category(&self) -> &'static str {
        self.info().1
    }

    pub fn load(&mut self, retail: &Retail) -> Result<(), String> {
        self.data = std::fs::read(&self.path).map_err(|e| format!("{}: {e}", self.path.display()))?;
        let rel = format!("game_data/packs/{}", self.rel_file());
        let base = retail.base(&rel, &self.data)?;
        self.entries = extract_entries(&self.data, &self.kind, base.as_deref())?;
        Ok(())
    }

    fn rel_file(&self) -> String {
        let ext = self.path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        format!("{}.{ext}", self.key)
    }

    fn speakers(&self) -> Vec<String> {
        let set: HashSet<&str> = self.entries.iter().filter(|e| e.role == "text" && !e.speaker.is_empty()).map(|e| e.speaker.as_str()).collect();
        let mut v: Vec<String> = set.into_iter().map(String::from).collect();
        v.sort();
        v
    }

    fn head(&self, d: &mut Py, key_name: &str) {
        let i = self.info();
        d.set(key_name, self.key.as_str())
            .set("pack", self.pack.as_str())
            .set("member", self.member.as_str())
            .set("kind", self.kind.as_str())
            .set("category", i.1)
            .set("scene", scene_of(&self.key))
            .set("font", i.2)
            .set("box_width", i.3)
            .set("box_lines", i.4);
    }

    pub fn as_json(&self) -> Py {
        let mut d = Py::dict();
        self.head(&mut d, "bank");
        d.set("source", format!("game_data/packs/{}.bxon", self.key)).set("count", self.entries.len());
        d.set("speakers", Py::List(self.speakers().into_iter().map(Py::Str).collect()));
        let entries = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let mut x = Py::dict();
                x.set("id", i).set("offset", e.offset).set("role", e.role).set("speaker", e.speaker.as_str()).set("location", e.location.as_str()).set("text", e.text.as_str());
                x
            })
            .collect();
        d.set("entries", Py::List(entries));
        d
    }

    pub fn meta_json(&self) -> Py {
        let mut d = Py::dict();
        self.head(&mut d, "key");
        d.set("count", self.entries.len()).set("speakers", self.speakers().len()).set("file", format!("banks/{}.json", self.key));
        d
    }
}

fn bxon_kind(path: &Path) -> String {
    use std::io::Read;
    let mut head = vec![0u8; 0x20];
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    head.truncate(n);
    if head.len() < 4 || &head[..4] != b"BXON" {
        return String::new();
    }
    let t = &head[0x0C.min(n)..];
    crate::pack::ascii_replace(&t[..t.iter().position(|&b| b == 0).unwrap_or(t.len())])
}

/// `pack_of`: the RomFS pack (relative path) that holds a file under `packs`.
fn pack_of(packs: &Path, path: &Path, cache: &mut HashMap<PathBuf, String>) -> String {
    let Some(dir) = path.parent() else { return String::new() };
    if let Some(v) = cache.get(dir) {
        return v.clone();
    }
    let mut cur = dir.to_path_buf();
    loop {
        let meta = cur.join("_pack.json");
        if meta.is_file() {
            let value = std::fs::read_to_string(&meta)
                .ok()
                .and_then(|t| json::loads(&t).ok())
                .and_then(|v| v.get("path").and_then(|p| p.as_str().map(String::from)))
                .map(|s| s.trim_start_matches('/').to_string())
                .unwrap_or_default();
            cache.insert(dir.to_path_buf(), value.clone());
            return value;
        }
        if cur == packs || cur.parent().is_none() {
            cache.insert(dir.to_path_buf(), String::new());
            return String::new();
        }
        cur = cur.parent().unwrap().to_path_buf();
    }
}

fn norm_key(k: &str) -> String {
    k.replace('\\', "/").trim_matches('/').to_string()
}

/// `all_banks`: every text bank under `game_data/packs` (not loaded), sorted like Windows paths.
pub fn all_banks(root: &Path, only: Option<&[String]>) -> Vec<Bank> {
    let packs = root.join("game_data").join("packs");
    let wanted: Option<HashSet<String>> = only.map(|o| o.iter().map(|k| norm_key(k)).collect());
    let mut files = vec![];
    let mut stack = vec![packs.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bxon")) {
                files.push(p);
            }
        }
    }
    files.sort_by_cached_key(|p| p.strip_prefix(&packs).unwrap_or(p).components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>());
    let kinds: Vec<String> = files.par_iter().map(|p| bxon_kind(p)).collect();
    let mut cache = HashMap::new();
    let mut out = vec![];
    for (path, kind) in files.into_iter().zip(kinds) {
        if !is_text_kind(&kind) {
            continue;
        }
        let relp = path.strip_prefix(&packs).unwrap().with_extension("");
        let key = relp.to_string_lossy().replace('\\', "/");
        if wanted.as_ref().is_some_and(|w| !w.contains(&key)) {
            continue;
        }
        let pack = pack_of(&packs, &path, &mut cache);
        if pack.is_empty() {
            continue;
        }
        let member = path.file_name().unwrap().to_string_lossy().into_owned();
        out.push(Bank { key, path, pack, member, kind, data: vec![], entries: vec![] });
    }
    out
}

/// `import_bank`: one bank by key, loaded.
pub fn import_bank(root: &Path, key: &str, retail: &Retail) -> Result<Bank, String> {
    let mut key = norm_key(key);
    if let Some(k) = key.strip_suffix(".json") {
        key = k.to_string();
    }
    let packs = root.join("game_data").join("packs");
    let path = packs.join(format!("{key}.bxon"));
    if !path.is_file() {
        return Err(format!("no text bank at game_data/packs/{key}.bxon"));
    }
    let kind = bxon_kind(&path);
    if !is_text_kind(&kind) {
        return Err(format!("{key}.bxon is a {}, not a text bank", py_repr_str(&kind)));
    }
    let pack = pack_of(&packs, &path, &mut HashMap::new());
    let member = path.file_name().unwrap().to_string_lossy().into_owned();
    let mut b = Bank { key, path, pack, member, kind, data: vec![], entries: vec![] };
    b.load(retail)?;
    Ok(b)
}

// ---------------------------------------------------------------------------------------------- rebuild

fn kind_of_data(d: &[u8]) -> String {
    let t = &d[0x0C.min(d.len())..0x20.min(d.len())];
    crate::pack::ascii_replace(&t[..t.iter().position(|&b| b == 0).unwrap_or(t.len())])
}

/// `rebuild_bank`: replace the strings at the given offsets (in this order) and return the new BXON bytes.
/// Only pointer positions found by the structure walk are re-aimed when a string moves.
pub fn rebuild_bank(d: &[u8], texts: &[(usize, String)]) -> Result<Vec<u8>, String> {
    let kind = kind_of_data(d);
    let found = if is_text_kind(&kind) { walk_every_place(d, &kind)? } else { FoundMap::new() };
    let mut bxon = Bxon::parse(d)?;
    for s in bxon.strings.iter_mut() {
        s.refs = match found.get(&s.offset) {
            Some(places) => {
                let mut p: Vec<usize> = places.iter().map(|p| p.pointer).collect::<HashSet<_>>().into_iter().collect();
                p.sort_unstable();
                p
            }
            None => vec![],
        };
    }
    let offsets: HashSet<usize> = bxon.strings.iter().map(|s| s.offset).collect();
    let mut reps: Vec<(usize, Vec<u8>)> = Vec::with_capacity(texts.len());
    let mut slot: HashMap<usize, usize> = HashMap::new();
    for (offset, tagged) in texts {
        if !offsets.contains(offset) {
            return Err(format!("offset 0x{offset:X} is not a string of this bank"));
        }
        let raw = game_bytes(tagged)?;
        let legacy = decode_utf16(&raw);
        if encode_utf16(&legacy) != raw {
            return Err(format!("the text at 0x{offset:X} contains a control code the BXON writer cannot reproduce: {}", py_repr_str(tagged)));
        }
        // a dict: a repeated offset keeps its first place and takes the last text
        match slot.get(offset) {
            Some(&k) => reps[k].1 = raw,
            None => {
                slot.insert(*offset, reps.len());
                reps.push((*offset, raw));
            }
        }
    }
    let (built, skipped) = bxon.rebuild_raw(&reps);
    if !skipped.is_empty() {
        let detail: Vec<String> = skipped.iter().take(4).map(|(o, why)| format!("0x{o:X}: {why}")).collect();
        return Err(format!("{} string(s) could not be written ({})", skipped.len(), detail.join("; ")));
    }
    Ok(built)
}

fn hex_i(v: i64) -> String {
    if v < 0 { format!("-0x{:X}", -v) } else { format!("0x{v:X}") }
}

/// Python `int(x)` of a JSON value.
pub fn py_int(v: &Py) -> Option<i64> {
    match v {
        Py::Int(i) => Some(*i),
        Py::Bool(b) => Some(*b as i64),
        Py::Float(f) if f.is_finite() => Some(f.trunc() as i64),
        Py::Str(s) => {
            let t = s.trim();
            let (neg, body) = match t.strip_prefix('-') {
                Some(b) => (true, b),
                None => (false, t.strip_prefix('+').unwrap_or(t)),
            };
            if body.is_empty() || body.starts_with('_') || body.ends_with('_') || body.contains("__") || !body.chars().all(|c| c.is_ascii_digit() || c == '_') {
                return None;
            }
            let n: i64 = body.replace('_', "").parse().ok()?;
            Some(if neg { -n } else { n })
        }
        _ => None,
    }
}

/// Python `str(x)` of a JSON value (scalars).
fn py_str(v: &Py) -> Option<String> {
    Some(match v {
        Py::Str(s) => s.clone(),
        Py::Int(i) => i.to_string(),
        Py::Float(f) => json::py_float(*f),
        Py::Bool(b) => if *b { "True".into() } else { "False".into() },
        Py::Null => "None".into(),
        _ => return None,
    })
}

/// `read_bank_json`.
pub fn read_bank_json(path: &Path) -> Result<Py, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = text.strip_prefix('\u{FEFF}').map(String::from).unwrap_or(text);
    let doc = json::loads(&text)?;
    if !matches!(doc, Py::Dict(_)) || doc.get("entries").is_none() {
        return Err(format!("{}: not a text bank file (no 'entries')", path.display()));
    }
    Ok(doc)
}

/// `texts_from_json`: offset -> text in document order; with `bank`, every string must be there exactly once.
pub fn texts_from_json(doc: &Py, bank: Option<&Bank>) -> Result<Vec<(usize, String)>, String> {
    let entries = doc.get("entries").and_then(|e| e.as_list()).ok_or("entry #0 has no numeric offset / text")?;
    let mut seen = HashSet::new();
    let mut texts = vec![];
    for (i, e) in entries.iter().enumerate() {
        let off = e.get("offset").and_then(py_int);
        let text = e.get("text").and_then(py_str);
        let (Some(off), Some(text)) = (off, text) else {
            return Err(format!("entry #{i} has no numeric offset / text"));
        };
        if !seen.insert(off) {
            return Err(format!("offset {} appears twice in the JSON", hex_i(off)));
        }
        if off < 0 {
            return Err(format!("offset {} is not a string of this bank", hex_i(off)));
        }
        texts.push((off as usize, text));
    }
    if let Some(bank) = bank {
        let known: HashSet<usize> = bank.entries.iter().map(|e| e.offset).collect();
        let have: HashSet<usize> = texts.iter().map(|t| t.0).collect();
        let mut unknown: Vec<usize> = have.difference(&known).copied().collect();
        unknown.sort_unstable();
        if !unknown.is_empty() {
            let l: Vec<String> = unknown.iter().take(5).map(|o| format!("0x{o:X}")).collect();
            return Err(format!("{} offset(s) are not strings of {}: {}", unknown.len(), bank.key, l.join(", ")));
        }
        let mut missing: Vec<usize> = known.difference(&have).copied().collect();
        missing.sort_unstable();
        if !missing.is_empty() {
            let l: Vec<String> = missing.iter().take(5).map(|o| format!("0x{o:X}")).collect();
            return Err(format!("{} string(s) of {} are missing from the JSON: {}", missing.len(), bank.key, l.join(", ")));
        }
    }
    Ok(texts)
}

// ---------------------------------------------------------------------------------------------- conditions + structure

/// `patch_conditions`: set the condition word (+8 of a 16-byte talk record) of the listed conversations.
pub fn patch_conditions(d: &[u8], edits: &[Py]) -> Result<Vec<u8>, String> {
    let mut out = d.to_vec();
    let (count, root) = root_of(d)?;
    let int = |e: &Py, k: &str, default: Option<i64>| -> Result<i64, String> {
        match e.get(k) {
            Some(v) => py_int(v).ok_or_else(|| format!("{k}: not a number")),
            None => default.ok_or_else(|| format!("missing {k:?}")),
        }
    };
    for e in edits {
        let (ch, t) = (int(e, "char", None)?, int(e, "talk", None)?);
        if ch >= count as i64 || ch < 0 {
            return Err(format!("character {ch} is not in this bank"));
        }
        let entry = root + 24 * ch as usize;
        let talks_n = u32_at(d, entry + 8)?;
        let talks = rel(d, entry + 12)?;
        let Some(talks) = talks.filter(|_| t >= 0 && t < talks_n as i64) else {
            return Err(format!("character {ch} has no conversation {t}"));
        };
        let word = (int(e, "group", None)? & 0xFF) | ((int(e, "min", None)? & 0xFF) << 8) | ((int(e, "time", None)? & 0xFF) << 16) | ((int(e, "first", Some(0))? & 0xFF) << 24);
        let at = talks + 16 * t as usize + 8;
        out.get_mut(at..at + 4).ok_or("condition word past the end")?.copy_from_slice(&(word as u32).to_le_bytes());
    }
    Ok(out)
}

fn utf8_at(d: &[u8], at: Option<usize>) -> Option<String> {
    let at = at?;
    if at >= d.len() {
        return None;
    }
    let end = d[at..].iter().position(|&b| b == 0).map_or(d.len(), |p| at + p);
    let s = String::from_utf8_lossy(&d[at..end]).into_owned();
    (!s.is_empty()).then_some(s)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `npc_ie_edit.dump_char`: the talk tree of one character as the editor's model.
pub fn dump_char(d: &[u8], ch: usize) -> Result<Py, String> {
    let (count, root) = root_of(d)?;
    if ch >= count as usize {
        return Err(format!("character {ch} is not in this bank ({count} rows)"));
    }
    let row = root + 24 * ch;
    let talks_n = u32_at(d, row + 8)?;
    let talks_at = rel(d, row + 12)?;
    let mut talks = vec![];
    if let Some(talks_at) = talks_at {
        for t in 0..talks_n as usize {
            let tk = talks_at + 16 * t;
            let (cond, redirect) = (u32_at(d, tk + 8)?, u32_at(d, tk + 12)?);
            let mut variants = vec![];
            if let Some((variants_n, variants_at)) = talk_variants(d, tk)? {
                for v in 0..variants_n {
                    let vr = variants_at + 12 * v;
                    let mut lines = vec![];
                    if let Some(lines_at) = rel(d, vr + 4)? {
                        for k in 0..u32_at(d, vr)? as usize {
                            let r = lines_at + 28 * k;
                            let child_n = u32_at(d, r)?;
                            let child = match rel(d, r + 4)? {
                                Some(c) => {
                                    let b = slice(d, c, block_end(d, c));
                                    let end = b.iter().rposition(|&x| x != b'@').map_or(0, |p| p + 1);
                                    hex(&b[..end])
                                }
                                None => String::new(),
                            };
                            let speaker = if u32_at(d, r + 0x10)? != 0 { cstr(d, rel(d, r + 0x10)?) } else { String::new() };
                            let text = if u32_at(d, r + 0x14)? != 0 { cstr(d, rel(d, r + 0x14)?) } else { String::new() };
                            let byte = |o: usize| d.get(r + o).copied().ok_or_else(|| "index out of range".to_string());
                            let mut l = Py::dict();
                            l.set("speaker", speaker)
                                .set("text", text)
                                .set("kind", byte(0x0A)?)
                                .set("b8", byte(8)?)
                                .set("b9", byte(9)?)
                                .set("b11", byte(0x0B)?)
                                .set("child_n", child_n)
                                .set("child", child)
                                .set("tail", u32_at(d, r + 0x18)?);
                            lines.push(l);
                        }
                    }
                    let mut vd = Py::dict();
                    vd.set("label", utf8_at(d, rel(d, vr + 8)?).map_or(Py::Null, Py::Str)).set("lines", Py::List(lines));
                    variants.push(vd);
                }
            }
            let mut td = Py::dict();
            td.set("group", cond & 0xFF)
                .set("min", (cond >> 8) & 0xFF)
                .set("time", (cond >> 16) & 0xFF)
                .set("first", cond >> 24)
                .set("redirect", redirect)
                .set("variants", Py::List(variants));
            talks.push(td);
        }
    }
    let mut out = Py::dict();
    out.set("talks", Py::List(talks));
    Ok(out)
}

struct Writer {
    out: Vec<u8>,
}

impl Writer {
    fn block(&mut self, payload: &[u8]) -> usize {
        while self.out.len() % 4 != 0 {
            self.out.push(0x40);
        }
        self.out.extend_from_slice(MARK);
        let at = self.out.len();
        self.out.extend_from_slice(payload);
        at
    }

    fn point(&mut self, field: usize, target: usize) {
        self.put(field, (target as u64).wrapping_sub(field as u64) as u32);
    }

    fn put(&mut self, at: usize, v: u32) {
        self.out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
}

fn truthy(v: Option<&Py>) -> Option<&Py> {
    v.filter(|v| match v {
        Py::Null => false,
        Py::Bool(b) => *b,
        Py::Int(i) => *i != 0,
        Py::Float(f) => *f != 0.0,
        Py::Str(s) => !s.is_empty(),
        Py::List(l) => !l.is_empty(),
        Py::Dict(d) => !d.is_empty(),
    })
}

fn get_int(m: &Py, k: &str, default: i64) -> Result<i64, String> {
    match m.get(k) {
        None => Ok(default),
        Some(v) => py_int(v).ok_or_else(|| format!("{k}: int() argument must be a string or a number")),
    }
}

fn get_u32(m: &Py, k: &str, default: i64) -> Result<u32, String> {
    let v = get_int(m, k, default)?;
    u32::try_from(v).map_err(|_| format!("'I' format requires 0 <= number <= 4294967295 ({k} = {v})"))
}

fn get_str(m: &Py, k: &str) -> String {
    match truthy(m.get(k)) {
        Some(v) => py_str(v).unwrap_or_default(),
        None => String::new(),
    }
}

/// Python `bytes.fromhex`.
fn from_hex(s: &str) -> Result<Vec<u8>, String> {
    let t: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    if t.len() % 2 != 0 {
        return Err("non-hexadecimal number found in fromhex() arg".into());
    }
    t.chunks(2)
        .map(|p| {
            let h: String = p.iter().collect();
            u8::from_str_radix(&h, 16).map_err(|_| "non-hexadecimal number found in fromhex() arg".to_string())
        })
        .collect()
}

/// `npc_ie_edit.rebuild_char`: write one character's whole talk tree at the end of the file.
pub fn rebuild_char(d: &[u8], ch: usize, model: &Py) -> Result<Vec<u8>, String> {
    let (count, root) = root_of(d)?;
    if ch >= count as usize {
        return Err(format!("character {ch} is not in this bank ({count} rows)"));
    }
    let row = root + 24 * ch;
    let mut w = Writer { out: d.to_vec() };
    let talks: &[Py] = truthy(model.get("talks")).and_then(|t| t.as_list()).unwrap_or(&[]);
    if talks.len() > 255 {
        return Err("more than 255 conversations".into());
    }
    if talks.is_empty() {
        w.put(row + 8, 0);
        w.put(row + 12, 0);
        return Ok(w.out);
    }
    let talks_at = w.block(&vec![0; 16 * talks.len()]);
    for (t, talk) in talks.iter().enumerate() {
        let tk = talks_at + 16 * t;
        let variants: &[Py] = truthy(talk.get("variants")).and_then(|v| v.as_list()).unwrap_or(&[]);
        let cond = (get_int(talk, "group", 0)? & 0xFF) | ((get_int(talk, "min", 0)? & 0xFF) << 8) | ((get_int(talk, "time", 15)? & 0xFF) << 16) | ((get_int(talk, "first", 0)? & 0xFF) << 24);
        let redirect = get_int(talk, "redirect", 0x4000_FFFF)? & 0xFFFF_FFFF;
        w.put(tk, variants.len() as u32);
        w.put(tk + 4, 0);
        w.put(tk + 8, cond as u32);
        w.put(tk + 12, redirect as u32);
        if variants.is_empty() {
            continue;
        }
        let variants_at = w.block(&vec![0; 12 * variants.len()]);
        w.point(tk + 4, variants_at);
        let mut number = 0u32;
        for (v, variant) in variants.iter().enumerate() {
            let vr = variants_at + 12 * v;
            let lines: &[Py] = truthy(variant.get("lines")).and_then(|l| l.as_list()).unwrap_or(&[]);
            w.put(vr, lines.len() as u32);
            if !lines.is_empty() {
                let lines_at = w.block(&vec![0; 28 * lines.len()]);
                w.point(vr + 4, lines_at);
                for (k, line) in lines.iter().enumerate() {
                    let r = lines_at + 28 * k;
                    w.put(r, get_u32(line, "child_n", 0)?);
                    w.out[r + 8] = (get_int(line, "b8", 0)? & 0xFF) as u8;
                    w.out[r + 9] = (get_int(line, "b9", 0xFF)? & 0xFF) as u8;
                    w.out[r + 0x0A] = (get_int(line, "kind", 0)? & 0xFF) as u8;
                    w.out[r + 0x0B] = (get_int(line, "b11", 0)? & 0xFF) as u8;
                    w.put(r + 0x0C, number);
                    w.put(r + 0x18, get_u32(line, "tail", 0)?);
                    number += 1;
                }
                for (k, line) in lines.iter().enumerate() {
                    let r = lines_at + 28 * k;
                    let child = from_hex(&get_str(line, "child"))?;
                    if !child.is_empty() {
                        let at = w.block(&child);
                        w.point(r + 4, at);
                    }
                    let speaker = get_str(line, "speaker");
                    if !speaker.is_empty() {
                        let mut b = game_bytes(&speaker)?;
                        b.extend_from_slice(b"\0\0");
                        let at = w.block(&b);
                        w.point(r + 0x10, at);
                    }
                    let mut b = game_bytes(&get_str(line, "text"))?;
                    b.extend_from_slice(b"\0\0");
                    let at = w.block(&b);
                    w.point(r + 0x14, at);
                }
            }
            if let Some(label) = truthy(variant.get("label")).and_then(py_str) {
                let mut b = label.into_bytes();
                b.push(0);
                let at = w.block(&b);
                w.point(vr + 8, at);
            }
        }
    }
    while w.out.len() % 4 != 0 {
        w.out.push(0x40);
    }
    w.put(row + 8, talks.len() as u32);
    w.point(row + 12, talks_at);
    Ok(w.out)
}

/// `npc_ie_edit.apply`: `doc` = {"<character id>": model}, applied in id order.
pub fn apply_structure(mut d: Vec<u8>, doc: &Py) -> Result<Vec<u8>, String> {
    let mut items: Vec<(i64, &Py)> = vec![];
    for (k, v) in doc.items() {
        let id = py_int(&Py::Str(k.clone())).ok_or_else(|| format!("invalid literal for int() with base 10: {}", py_repr_str(k)))?;
        items.push((id, v));
    }
    items.sort_by_key(|x| x.0);
    for (id, model) in items {
        let ch = usize::try_from(id).map_err(|_| format!("character {id} is not in this bank"))?;
        d = rebuild_char(&d, ch, model)?;
    }
    Ok(d)
}

fn pending_file(root: &Path, dir: &str, key: &str) -> Option<Py> {
    let p = root.join("build").join(dir).join(format!("{}.json", key.replace('/', "_")));
    json::load_file(&p).ok()
}

// ---------------------------------------------------------------------------------------------- commands

fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn mkparent(p: &Path) -> Result<(), String> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    Ok(())
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\r', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

pub const TAGS_DOC: &str = "Strings are UTF-16LE with these codes (see ``tags`` for the full table):

    U+0001 base U+0002 reading U+0003   furigana        -> {ruby:base|reading}
    U+0004 + slot                       message argument -> {PLAYER}, {NAME}, ...
    U+000D                              wait for button  -> {CR}
    U+001F                              next message box -> {PAGE} (tool-only)

A literal ``{`` or ``}`` in the text is written ``{{`` / ``}}``.
";

/// `cmd_tags` output.
pub fn tags_text() -> String {
    let mut out = format!("{TAGS_DOC}\n");
    out.push_str("message argument slots:\n");
    for (slot, name) in ARG_NAMES {
        out.push_str(&format!("  {{v:{slot:X}}} = {{{name}}}\n"));
    }
    out.push_str("formatting switches (meaning undecoded, they bracket small-print notes):\n");
    out.push_str("  {FMT:66} ... {FMT:64}\n");
    out
}

fn load_all(banks: &mut [Bank], retail: &Retail) -> Result<(), String> {
    banks.par_iter_mut().map(|b| b.load(retail).map_err(|e| format!("{}: {e}", b.key))).collect::<Result<Vec<()>, String>>()?;
    Ok(())
}

/// `cmd_banks`.
pub fn cmd_banks(root: &Path, grep: &str, limit: usize, log: &dyn Fn(String)) -> Result<(), String> {
    let mut banks = all_banks(root, None);
    let total = banks.len();
    let needle = grep.to_lowercase();
    let retail = Retail::load(root);
    let mut chosen: Vec<&mut Bank> = banks.iter_mut().filter(|b| needle.is_empty() || b.key.to_lowercase().contains(&needle)).collect();
    if limit > 0 {
        chosen.truncate(limit);
    }
    chosen.par_iter_mut().map(|b| b.load(&retail).map_err(|e| format!("{}: {e}", b.key))).collect::<Result<Vec<()>, String>>()?;
    let mut by_kind: std::collections::BTreeMap<String, usize> = Default::default();
    for b in &chosen {
        *by_kind.entry(b.kind.clone()).or_default() += 1;
        log(format!("{:52} {:20} {:5} strings  [{}]", b.key, b.kind, b.entries.len(), b.category()));
    }
    log(format!("\n{} bank(s) shown, {total} text banks in total", chosen.len()));
    for (k, n) in by_kind {
        log(format!("  {k:24} {n:4}"));
    }
    Ok(())
}

/// `cmd_export`: every bank (or `only`) to `game_assets/text` (`text_dir` overrides it).
pub fn cmd_export(root: &Path, only: Option<&[String]>, no_csv: bool, text_dir: Option<&Path>, log: &dyn Fn(String)) -> Result<(), String> {
    let mut banks = all_banks(root, only);
    if banks.is_empty() {
        return Err("no text banks matched".into());
    }
    let text_dir = text_dir.map(Path::to_path_buf).unwrap_or_else(|| root.join("game_assets").join("text"));
    let banks_dir = text_dir.join("banks");
    std::fs::create_dir_all(&banks_dir).map_err(|e| e.to_string())?;
    let retail = Retail::load(root);
    load_all(&mut banks, &retail)?;
    banks
        .par_iter()
        .map(|b| {
            let out = banks_dir.join(format!("{}.json", b.key));
            mkparent(&out)?;
            crate::extract::write_text(&out, &(json::dumps_utf8_with_indent(&b.as_json(), 1) + "\n")).map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<()>, String>>()?;
    let total: usize = banks.iter().map(|b| b.entries.len()).sum();
    let mut families: std::collections::BTreeMap<&str, usize> = Default::default();
    for b in &banks {
        *families.entry(b.category()).or_default() += 1;
    }
    let rel_text = text_dir.strip_prefix(root).unwrap_or(&text_dir).display().to_string();
    if only.is_some() {
        log(format!("exported {} bank(s) / {} strings to {} (index.json and text.csv left alone)", banks.len(), group(total), banks_dir.strip_prefix(root).unwrap_or(&banks_dir).display()));
        return Ok(());
    }
    let wanted: HashSet<String> = banks.iter().map(|b| format!("banks/{}.json", b.key)).collect();
    let mut stack = vec![banks_dir.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json")) {
                let rel = p.strip_prefix(&text_dir).unwrap().to_string_lossy().replace('\\', "/");
                if !wanted.contains(&rel) {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
    }
    let mut index = Py::dict();
    let mut fam = Py::dict();
    for (k, n) in &families {
        fam.set(k, *n);
    }
    index
        .set("generated_by", "tools/text_tool.py export")
        .set("source", "game_data/packs")
        .set("count", banks.len())
        .set("entries", total)
        .set("families", fam)
        .set("banks", Py::List(banks.iter().map(|b| b.meta_json()).collect()));
    crate::extract::write_text(&text_dir.join("index.json"), &(json::dumps_utf8_with_indent(&index, 1) + "\n")).map_err(|e| e.to_string())?;
    if !no_csv {
        let mut csv = String::from("\u{FEFF}bank,pack,id,role,speaker,location,text\r\n");
        for b in &banks {
            for e in &b.entries {
                let f = [b.key.as_str(), b.pack.as_str(), &e.offset.to_string(), e.role, &e.speaker, &e.location, &e.text];
                csv.push_str(&f.iter().map(|x| csv_field(x)).collect::<Vec<_>>().join(","));
                csv.push_str("\r\n");
            }
        }
        std::fs::write(text_dir.join("text.csv"), csv).map_err(|e| e.to_string())?;
    }
    let mut sizes: std::collections::BTreeMap<&str, usize> = Default::default();
    for b in &banks {
        *sizes.entry(b.category()).or_default() += b.entries.len();
    }
    let mut lines = vec![
        "# Text banks".to_string(),
        String::new(),
        "Generated by `python tools/text_tool.py export` - do not edit by hand.".into(),
        String::new(),
        format!("{} banks, {} strings. One editable JSON per bank", banks.len(), group(total)),
        "in `banks/`; `text.csv` is the same data as a spreadsheet.".into(),
        String::new(),
        "| Category | Banks |".into(),
        "|---|---:|".into(),
    ];
    for (c, n) in &families {
        lines.push(format!("| {c} | {n} ({} strings) |", group(sizes[c])));
    }
    lines.extend([
        String::new(),
        "Open a bank in DQXI Studio (Dialogues section) or edit the JSON and run".into(),
        "`python tools/text_tool.py import --bank KEY --json FILE`, then".into(),
        "`save-mod`. Tags are listed by `python tools/text_tool.py tags`.".into(),
        String::new(),
    ]);
    crate::extract::write_text(&text_dir.join("INDEX.md"), &lines.join("\n")).map_err(|e| e.to_string())?;
    log(format!("exported {} banks / {} strings to {rel_text} (JSON per bank{})", banks.len(), group(total), if no_csv { "" } else { " + text.csv" }));
    for (c, n) in &families {
        log(format!("  {c:28} {n:4} banks"));
    }
    Ok(())
}

fn edit_path(root: &Path, key: &str) -> PathBuf {
    let mut p = root.join("build").join("text_edits");
    for part in key.split('/') {
        p.push(part);
    }
    let last = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    p.set_file_name(format!("{last}.bxon"));
    p
}

/// `cmd_import`: rebuild one bank from edited JSON into `out` (default build/text_edits/<key>.bxon).
pub fn cmd_import(root: &Path, key: &str, json_path: &Path, out: Option<&Path>) -> Result<String, String> {
    let retail = Retail::load(root);
    let bank = import_bank(root, key, &retail)?;
    let doc = read_bank_json(json_path)?;
    if let Some(b) = truthy(doc.get("bank")) {
        let named = py_str(b).unwrap_or_default();
        if named != bank.key {
            return Err(format!("the JSON is for {named}, not {}", bank.key));
        }
    }
    let texts = texts_from_json(&doc, Some(&bank))?;
    let built = rebuild_bank(&bank.data, &texts)?;
    let out = out.map(Path::to_path_buf).unwrap_or_else(|| edit_path(root, &bank.key));
    mkparent(&out)?;
    std::fs::write(&out, &built).map_err(|e| e.to_string())?;
    let by: HashMap<usize, &String> = texts.iter().map(|(o, t)| (*o, t)).collect();
    let mut changed = 0;
    for e in &bank.entries {
        if game_raw(by[&e.offset])? != game_raw(&e.text)? {
            changed += 1;
        }
    }
    Ok(format!("{}: {} strings, {changed} changed, {} -> {} bytes -> {}", bank.key, texts.len(), group(bank.data.len()), group(built.len()), out.display()))
}

/// The texts the mod changes in one bank: offset in the game's own file -> text.
pub fn mod_texts(root: &Path, key: &str, pack: &str, member: &str) -> HashMap<usize, String> {
    let read = || -> Option<HashMap<usize, String>> {
        let packed = std::fs::read(root.join("mod").join("romfs").join(pack.trim_start_matches('/'))).ok()?;
        let base = std::fs::read(root.join("game_data").join("packs").join(format!("{key}.bxon"))).ok()?;
        let p = crate::pack::Pack::parse(&packed).ok()?;
        let edit = p.data(p.entries.iter().find(|e| e.name == member)?);
        if edit == base { None } else { crate::merge::edited_texts(&base, edit).ok() }
    };
    read().unwrap_or_default()
}

/// Rebuilds a bank with the texts the mod already has (after its conversations or conditions changed).
pub fn save_mod_texts(root: &Path, key: &str) -> Result<Vec<String>, String> {
    let bank = import_bank(root, key, &Retail::load(root))?;
    let edits = mod_texts(root, &bank.key, &bank.pack, &bank.member);
    let texts = bank.entries.iter().map(|e| (e.offset, edits.get(&e.offset).unwrap_or(&e.text).clone())).collect();
    save_bank(root, bank, texts, None)
}

/// `cmd_save_mod`: rebuild one bank (plus pending conversation structure / condition edits) and stage its pack
/// into `<mod_dir>/romfs` (default `mod/`). Returns the printed lines.
pub fn cmd_save_mod(root: &Path, key: &str, json_path: &Path, mod_dir: Option<&Path>) -> Result<Vec<String>, String> {
    let retail = Retail::load(root);
    let bank = import_bank(root, key, &retail)?;
    let doc = read_bank_json(json_path)?;
    let texts = texts_from_json(&doc, Some(&bank))?;
    save_bank(root, bank, texts, mod_dir)
}

fn save_bank(root: &Path, bank: Bank, texts: Vec<(usize, String)>, mod_dir: Option<&Path>) -> Result<Vec<String>, String> {
    let mut lines = vec![];
    let mut built = rebuild_bank(&bank.data, &texts)?;
    let mut structure_keys: HashSet<String> = HashSet::new();
    if bank.key.ends_with("/npc_ie")
        && let Some(structure) = pending_file(root, "npc_structure", &bank.key)
            && !structure.items().is_empty() {
                structure_keys = structure.items().iter().map(|(k, _)| k.clone()).collect();
                built = apply_structure(built, &structure)?;
                lines.push(format!("rewrote the conversations of {} character(s)", structure.items().len()));
            }
    let edits: Vec<Py> = pending_file(root, "npc_conditions", &bank.key)
        .and_then(|p| p.as_list().map(|l| l.to_vec()))
        .unwrap_or_default()
        .into_iter()
        .filter(|e| !structure_keys.contains(&e.get("char").and_then(py_str).unwrap_or_else(|| "None".into())))
        .collect();
    if !edits.is_empty() {
        built = patch_conditions(&built, &edits)?;
        lines.push(format!("applied {} conversation condition edit(s)", edits.len()));
    }
    let out = edit_path(root, &bank.key);
    mkparent(&out)?;
    std::fs::write(&out, &built).map_err(|e| e.to_string())?;
    let mod_dir = mod_dir.map(Path::to_path_buf).unwrap_or_else(|| root.join("mod"));
    let work = root.join("build").join("staged").join("text");
    let info = crate::modfs::stage_member(root, &bank.pack, &bank.member, &built, &mod_dir, Some(&work))?;
    lines.push(format!("{}: {} strings, {} -> {} bytes", bank.key, texts.len(), group(bank.data.len()), group(built.len())));
    lines.push(format!("staged {} into {}: {} bytes (retail {})", bank.member, bank.pack, group(info.size), group(info.original_size as usize)));
    let shown: PathBuf = info.mod_file.strip_prefix(root).unwrap_or(&info.mod_file).components().collect();
    lines.push(format!("  -> {}", shown.display()));
    lines.push("export it with: python tools/export_mod.py --target luma".into());
    Ok(lines)
}

/// `cmd_verify`: every string re-encodes and every bank rebuilds byte-identically. Returns the failure count.
pub fn cmd_verify(root: &Path, bank: Option<&str>, limit: usize, log: &dyn Fn(String)) -> Result<usize, String> {
    let only = bank.map(|b| vec![b.to_string()]);
    let mut banks = all_banks(root, only.as_deref());
    if limit > 0 {
        banks.truncate(limit);
    }
    let retail = Retail::load(root);
    let results: Vec<Result<usize, String>> = banks
        .par_iter_mut()
        .map(|b| {
            b.load(&retail)?;
            let texts: Vec<(usize, String)> = b.entries.iter().map(|e| (e.offset, e.text.clone())).collect();
            let bx = Bxon::parse(&b.data)?;
            let raw_by: HashMap<usize, Vec<u32>> = bx.strings.iter().map(|s| (s.offset, decode_cps(&s.raw))).collect();
            let mut n = 0;
            for e in &b.entries {
                let raw = &raw_by[&e.offset];
                check_codec(raw)?;
                if &game_raw(&e.text)? != raw {
                    return Err(format!("tag round trip changed 0x{:X}", e.offset));
                }
                n += 1;
            }
            let built = rebuild_bank(&b.data, &texts)?;
            if built != b.data {
                let first = built.iter().zip(&b.data).position(|(x, y)| x != y).unwrap_or(built.len().min(b.data.len()));
                return Err(format!("\u{0}rebuild differs at 0x{first:X}"));
            }
            Ok(n)
        })
        .collect();
    let mut failures = 0;
    let mut strings = 0;
    for (b, r) in banks.iter().zip(results) {
        match r {
            Ok(n) => strings += n,
            Err(e) => {
                failures += 1;
                match e.strip_prefix('\u{0}') {
                    Some(m) => log(format!("  [FAIL] {}: {m}", b.key)),
                    None => log(format!("  [FAIL] {}: {e}", b.key)),
                }
            }
        }
    }
    log(format!("\n{} banks, {} strings re-encoded, {failures} failure(s)", banks.len(), group(strings)));
    Ok(failures)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cps(s: &str) -> Vec<u32> {
        s.chars().map(|c| c as u32).collect()
    }

    #[test]
    fn every_control_code_round_trips() {
        let cases = [
            ("plain text", "plain text"),
            ("{literal}", "{{literal}}"),
            ("\x01使\x02つか\x03う", "{ruby:使|つか}う"),
            ("\x04\x01は", "{PLAYER}は"),
            ("\x04\x02", "{NAME}"),
            ("\x04\x03", "{TARGET}"),
            ("\x04\x04", "{PARTY3}"),
            ("\x04\x05", "{ITEM}"),
            ("\x04\x06", "{ITEM2}"),
            ("\x04\x07", "{ITEM3}"),
            ("\x04\x08", "{NUMBER}"),
            ("\x04\x0F", "{NUMBER8}"),
            ("\x04\x20", "{v:20}"),
            ("\x04\x66note\x04\x64", "{FMT:66}note{FMT:64}"),
            ("line\r\nnext", "line{CR}\nnext"),
            ("page\x1fbreak", "page{PAGE}break"),
            ("tab\there", "tab{c09}here"),
        ];
        for (raw, tagged) in cases {
            assert_eq!(game_string(&cps(raw)), tagged, "{raw:?}");
            assert_eq!(game_raw(tagged).unwrap(), cps(raw), "{tagged:?}");
            check_codec(&cps(raw)).unwrap();
        }
    }

    #[test]
    fn unknown_tag_is_refused_and_braces_escape() {
        assert!(game_raw("hello {BOGUS} world").is_err());
        assert!(game_raw("{FMT:01}").is_err());
        assert_eq!(game_raw("{{PLAYER}}").unwrap(), cps("{PLAYER}"));
    }

    #[test]
    fn legacy_writer_matches_the_codec_for_plain_tags() {
        for t in ["{ruby:使|つか}う", "{v:1}は{CR}\n{PAGE}", "{c09}x", "{BOGUS}"] {
            let raw = encode_utf16(t);
            assert_eq!(encode_utf16(&decode_utf16(&raw)), raw, "{t}");
        }
    }

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
    }

    #[test]
    fn banks_rebuild_byte_identically() {
        // tests/test_text.py BankTest on the two banks it names (the full sweep is `dqxi text verify`)
        let r = root();
        let retail = Retail::load(&r);
        for key in ["param/region/r001/npc_ie", "ui/common_3d/shop_msg"] {
            let Ok(b) = import_bank(&r, key, &retail) else { return };
            let texts: Vec<(usize, String)> = b.entries.iter().map(|e| (e.offset, e.text.clone())).collect();
            assert_eq!(rebuild_bank(&b.data, &texts).unwrap(), b.data, "{key}");
            let mut doc = b.as_json();
            if let Some(Py::List(l)) = doc.get("entries").cloned() {
                let mut l = l;
                l.pop();
                doc.set("entries", Py::List(l));
            }
            assert!(texts_from_json(&doc, Some(&b)).is_err(), "a missing offset must be refused");
        }
    }

    #[test]
    fn longer_text_is_relocated_and_readable() {
        let r = root();
        let retail = Retail::load(&r);
        let Ok(b) = import_bank(&r, "ui/common_3d/shop_msg", &retail) else { return };
        let target = b.entries.iter().find(|e| e.role == "text" && e.location == "row[0].1[2]").unwrap();
        let longer = "{ITEM} welcome, traveller! ".repeat(3);
        let texts: Vec<(usize, String)> = b.entries.iter().map(|e| (e.offset, if e.offset == target.offset { longer.clone() } else { e.text.clone() })).collect();
        let built = rebuild_bank(&b.data, &texts).unwrap();
        assert!(built.len() > b.data.len());
        let again = extract_entries(&built, &b.kind, None).unwrap();
        assert!(again.iter().any(|e| e.text == longer));
        let old: HashMap<usize, &str> = b.entries.iter().map(|e| (e.offset, e.text.as_str())).collect();
        for e in &again {
            if let Some(o) = old.get(&e.offset)
                && e.text != longer {
                    assert_eq!(&e.text, o);
                }
        }
    }

    /// A longer text moves to the end of the file: every line that used the old one has to follow.
    #[test]
    fn a_text_used_by_several_lines_changes_in_all_of_them() {
        let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game_data/packs/param/region");
        for region in ["r001", "r010"] {
            let Ok(d) = std::fs::read(packs.join(region).join("npc_ie.bxon")) else { continue };
            let found = walk_every_place(&d, "CharacterIEData").unwrap();
            let listed: HashSet<usize> = Bxon::parse(&d).unwrap().strings.iter().map(|s| s.offset).collect();
            let Some((&at, places)) = found.iter().filter(|(at, _)| listed.contains(at)).max_by_key(|(at, p)| (p.len(), **at)) else { continue };
            let long = "a longer text ".repeat(9);
            let out = rebuild_bank(&d, &[(at, long.clone())]).unwrap();
            for p in places {
                assert_eq!(cstr(&out, rel(&out, p.pointer).unwrap()), long, "{region} {}", p.location);
            }
        }
    }

    #[test]
    fn npc_structure_rebuild_keeps_the_model() {
        // npc_ie_edit selftest on one region: every 7th character with talks rewritten, dumps unchanged
        let p = root().join("game_data/packs/param/region/r001/npc_ie.bxon");
        let Ok(d) = std::fs::read(&p) else { return };
        let count = u32_at(&d, 0x20).unwrap() as usize;
        let before: Vec<Py> = (0..count).map(|c| dump_char(&d, c).unwrap()).collect();
        let mut doc = Py::dict();
        for (c, m) in before.iter().enumerate() {
            if c % 7 == 0 && m.get("talks").and_then(|t| t.as_list()).is_some_and(|t| !t.is_empty()) {
                doc.set(&c.to_string(), m.clone());
            }
        }
        let out = apply_structure(d.clone(), &doc).unwrap();
        for c in 0..count {
            assert_eq!(dump_char(&out, c).unwrap(), before[c], "character {c}");
        }
        walk_for_kind(&out, "CharacterIEData").unwrap();
    }
}
