//! Add rows to a BXON parameter table: port of `tools/bxon_grow.py` (grow with pointer fixes and a full
//! re-decode check, item-table growth helpers, placeholder claims, the CLI).

use crate::paths::Shown;
use crate::table::{Field, Schemas, Table, Val};
use std::collections::HashSet;
use std::path::Path;

const MARK: &[u8] = b"&&&&";

fn u32at(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}
fn put32(d: &mut [u8], o: usize, v: u32) {
    d[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn find(h: &[u8], n: &[u8], from: usize) -> Option<usize> {
    h.get(from..)?.windows(n.len()).position(|w| w == n).map(|i| i + from)
}

/// (row count, array offset, array end) of the root array.
pub fn root_geometry(data: &[u8]) -> Result<(usize, usize, usize), String> {
    if data.len() < 0x28 || &data[..4] != b"BXON" {
        return Err("not a BXON file".into());
    }
    let (count, rel) = (u32at(data, 0x20) as usize, u32at(data, 0x24));
    if count == 0 || rel == 0 || count > 1_000_000 {
        return Err("this BXON has no root row array".into());
    }
    let root = 0x24u32.wrapping_add(rel) as usize;
    if root + 4 > data.len() || root % 4 != 0 {
        return Err(format!("root array offset 0x{root:X} is not inside the file"));
    }
    let end = find(data, MARK, root).unwrap_or(data.len());
    Ok((count, root, end))
}

/// (row size, string pointer offsets) of a schema table.
pub fn pointer_offsets_from_schema(schemas: &Schemas, table: &str) -> Result<(usize, Vec<usize>), String> {
    let spec = schemas.get(table).ok_or_else(|| format!("no schema for {table}; pass --pointer-offsets and --row-size"))?;
    let row_size = spec.entry.get("row_size").and_then(crate::json::Py::as_int).ok_or("schema has no row_size")? as usize;
    let mut offsets = vec![];
    for f in &spec.fields {
        if f.kind != "string" {
            continue;
        }
        if f.offset % 4 != 0 {
            return Err(format!("{table}: string field {} at +{} is not 4-byte aligned", f.name, f.offset));
        }
        offsets.push(f.offset);
    }
    offsets.sort_unstable();
    offsets.dedup();
    Ok((row_size, offsets))
}

/// `grow_table`: `rows` copies of `source_row` inserted before row `at` (-1: appended).
pub fn grow_table(data: &[u8], row_size: usize, pointer_offsets: &[usize], rows: usize, source_row: i64, at: i64) -> Result<Vec<u8>, String> {
    if rows < 1 {
        return Err("rows must be >= 1".into());
    }
    if row_size == 0 || row_size % 4 != 0 {
        return Err(format!("row size {row_size} is not a positive multiple of 4"));
    }
    let bad: Vec<usize> = pointer_offsets.iter().copied().filter(|&o| o % 4 != 0 || o + 4 > row_size).collect();
    if !bad.is_empty() {
        return Err(format!("pointer offsets {bad:?} are not 4-byte aligned fields of a {row_size}-byte row"));
    }
    let (count, root, end) = root_geometry(data)?;
    if end - root != count * row_size {
        return Err(format!(
            "root array is {} bytes for {} rows, which is not {row_size} bytes per row; the schema does not match this table",
            group(end - root),
            group(count)
        ));
    }
    let source_row = if source_row < 0 { source_row + count as i64 } else { source_row };
    if !(0..count as i64).contains(&source_row) {
        return Err(format!("source row {source_row} is outside 0..{}", count - 1));
    }
    let at = match at {
        -1 => count as i64,
        a if a < 0 => return Err(format!("insert position {a} is invalid")),
        a => a,
    };
    if at > count as i64 {
        return Err(format!("insert position {at} is outside 0..{count}"));
    }
    let (source_row, at) = (source_row as usize, at as usize);
    let delta = rows * row_size;
    let src = root + source_row * row_size;
    let mut new_rows = vec![];
    for i in 0..rows {
        let row_pos = root + (at + i) * row_size;
        let mut row = data[src..src + row_size].to_vec();
        for &off in pointer_offsets {
            let value = u32at(&row, off);
            if value == 0 {
                continue;
            }
            let target = ((src + off) as u32).wrapping_add(value) as usize;
            let moved = if target >= end { target + delta } else { target };
            put32(&mut row, off, (moved as u32).wrapping_sub((row_pos + off) as u32));
        }
        new_rows.extend(row);
    }
    let mut out = data[..root].to_vec();
    out.extend_from_slice(&data[root..root + at * row_size]);
    out.extend(new_rows);
    out.extend_from_slice(&data[root + at * row_size..end]);
    for r in 0..count {
        let nr = if r < at { r } else { r + rows };
        let (old_pos, pos) = (root + r * row_size, root + nr * row_size);
        for &off in pointer_offsets {
            let value = u32at(data, old_pos + off);
            if value == 0 {
                continue;
            }
            let target = ((old_pos + off) as u32).wrapping_add(value) as usize;
            let moved = if target >= end { target + delta } else { target };
            put32(&mut out, pos + off, (moved as u32).wrapping_sub((pos + off) as u32));
        }
    }
    out.extend_from_slice(&data[end..]);
    put32(&mut out, 0x20, (count + rows) as u32);
    verify_growth(data, &out, row_size, pointer_offsets, rows, source_row as i64, &HashSet::new(), at as i64)?;
    Ok(out)
}

pub struct GrowthSummary {
    pub rows_before: usize,
    pub rows_after: usize,
    pub bytes_before: usize,
    pub bytes_after: usize,
}

fn block(buf: &[u8], start: usize) -> &[u8] {
    let n = find(buf, MARK, start).unwrap_or(buf.len());
    buf.get(start..n.max(start)).unwrap_or(&[])
}

/// `verify_growth`: the grown table decodes to the old table plus the new rows.
#[allow(clippy::too_many_arguments)]
pub fn verify_growth(old: &[u8], new: &[u8], row_size: usize, ptrs: &[usize], rows: usize, source_row: i64, edited: &HashSet<usize>, at: i64) -> Result<GrowthSummary, String> {
    let (oc, oroot, oend) = root_geometry(old)?;
    let (nc, nroot, nend) = root_geometry(new)?;
    if nroot != oroot {
        return Err(format!("the row array moved (0x{oroot:X} -> 0x{nroot:X})"));
    }
    if nc != oc + rows {
        return Err(format!("row count {nc} != {oc} + {rows}"));
    }
    if nend - nroot != nc * row_size {
        return Err("the rebuilt root array is not (count + rows) * row_size bytes".into());
    }
    if nend != oend + rows * row_size {
        return Err("the array did not grow by exactly rows * row_size".into());
    }
    let source_row = if source_row < 0 { (source_row + oc as i64) as usize } else { source_row as usize };
    let at = if at < 0 { oc } else { at as usize };
    let tgt = |pos: usize, v: u32| if v != 0 { (pos as u32).wrapping_add(v) as usize } else { 0 };
    for r in 0..oc {
        let nr = if r < at { r } else { r + rows };
        for off in (0..row_size).step_by(4) {
            let (op, np) = (oroot + r * row_size + off, nroot + nr * row_size + off);
            let (o, n) = (u32at(old, op), u32at(new, np));
            if ptrs.contains(&off) {
                let (ot, nt) = (tgt(op, o), tgt(np, n));
                if (ot != 0) != (nt != 0) {
                    return Err(format!("row {r} field +{off} lost its string"));
                }
                if nt == 0 {
                    continue;
                }
                if nt + 2 > new.len() {
                    return Err(format!("row {r} field +{off} points outside the file"));
                }
                if block(old, ot) != block(new, nt) {
                    return Err(format!("row {r} field +{off} changed its string"));
                }
            } else if o != n {
                return Err(format!("row {r} field +{off} changed {o} -> {n}"));
            }
        }
    }
    let src_off = oroot + source_row * row_size;
    for i in 0..rows {
        let row_pos = nroot + (at + i) * row_size;
        for off in (0..row_size).step_by(4) {
            let (n, o) = (u32at(new, row_pos + off), u32at(old, src_off + off));
            if ptrs.contains(&off) {
                let (nt, ot) = (tgt(row_pos + off, n), tgt(src_off + off, o));
                if (nt != 0) != (ot != 0) {
                    return Err(format!("new row {i} field +{off} lost its string"));
                }
                if nt != 0 && block(new, nt) != block(old, ot) {
                    return Err(format!("new row {i} field +{off} string differs from the source row"));
                }
            } else if o != n && !edited.contains(&off) {
                return Err(format!("new row {i} field +{off} was not copied from the source row"));
            }
        }
    }
    if new[nend..] != old[oend..] {
        return Err("data behind the row array changed; that is not a pure insertion".into());
    }
    Ok(GrowthSummary { rows_before: oc, rows_after: nc, bytes_before: old.len(), bytes_after: new.len() })
}

/// `claim_placeholder`: an unused row (`id == 0`) becomes a copy of `source_row` with a new id.
pub fn claim_placeholder(data: &[u8], row_size: usize, ptrs: &[usize], source_row: usize, dest_row: usize, id_offset: usize, new_id: u16) -> Result<Vec<u8>, String> {
    let (count, root, _) = root_geometry(data)?;
    for row in [source_row, dest_row] {
        if row >= count {
            return Err(format!("row {row} is outside the table (0..{})", count - 1));
        }
    }
    let (src, dst) = (root + source_row * row_size, root + dest_row * row_size);
    if u16::from_le_bytes([data[dst + id_offset], data[dst + id_offset + 1]]) != 0 {
        return Err(format!("row {dest_row} is not a placeholder (id != 0)"));
    }
    let mut out = data.to_vec();
    out[dst..dst + row_size].copy_from_slice(&data[src..src + row_size]);
    for &off in ptrs {
        let value = u32at(data, src + off) as i32;
        if value != 0 {
            let v = (src + off) as i64 + value as i64 - (dst + off) as i64;
            put32(&mut out, dst + off, v as i32 as u32);
        }
    }
    out[dst + id_offset..dst + id_offset + 2].copy_from_slice(&new_id.to_le_bytes());
    Ok(out)
}

const ITEM_COUNT_LITERAL: u32 = 0x0012_0778;

/// `grow_kana_order`: item row indices appended to item_kana_order.bxon.
pub fn grow_kana_order(data: &[u8], new_rows: &[usize]) -> Result<Vec<u8>, String> {
    let (count, root, end) = root_geometry(data)?;
    if end - root != count * 2 || end != data.len() {
        return Err("item_kana_order.bxon is not a trailing u16 array of its count".into());
    }
    let mut out = data.to_vec();
    for &r in new_rows {
        out.extend_from_slice(&(r as u16).to_le_bytes());
    }
    put32(&mut out, 0x20, (count + new_rows.len()) as u32);
    Ok(out)
}

/// `patch_item_count`: the engine's expected item count (the word at 0x120778).
pub fn patch_item_count(code: &[u8], old: u32, new: u32) -> Result<Vec<u8>, String> {
    let o = (ITEM_COUNT_LITERAL - crate::codebin::BASE) as usize;
    let cur = u32at(code, o);
    if cur != old {
        return Err(format!("code.bin item count at {ITEM_COUNT_LITERAL:#x} is {cur}, expected {old}; refusing to patch an unknown executable"));
    }
    let mut out = code.to_vec();
    put32(&mut out, o, new);
    Ok(out)
}

// ------------------------------------------------------------------------------------ CLI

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

/// Python `repr(str)`.
pub fn py_repr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::from(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if !py_printable(c) => {
                let u = c as u32;
                if u < 0x100 {
                    out.push_str(&format!("\\x{u:02x}"));
                } else if u < 0x10000 {
                    out.push_str(&format!("\\u{u:04x}"));
                } else {
                    out.push_str(&format!("\\U{u:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// `str.isprintable()` for one character: false for controls (Cc), format characters (Cf), surrogates,
/// private use (Co), unassigned noncharacters and separators other than the ASCII space (Zs, Zl, Zp).
fn py_printable(c: char) -> bool {
    let u = c as u32;
    let control = u < 0x20 || (0x7F..0xA0).contains(&u);
    let separator = matches!(u, 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000);
    let format = matches!(u, 0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E
        | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A
        | 0xE0001 | 0xE0020..=0xE007F);
    let private = (0xE000..=0xF8FF).contains(&u) || u >= 0xF0000;
    let nonchar = (0xFDD0..=0xFDEF).contains(&u) || (u & 0xFFFE) == 0xFFFE;
    !(control || separator || format || private || nonchar)
}

fn val_repr(v: &Val) -> String {
    match v {
        Val::Str(s) => py_repr_str(s),
        Val::Int(i) => i.to_string(),
        Val::Float(f) => crate::json::py_float(*f),
    }
}

/// `int(text, 0)`
pub fn py_int0(t: &str) -> Option<i64> {
    let t = t.trim();
    let (neg, body) = match t.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let body = body.replace('_', "");
    let lower = body.to_ascii_lowercase();
    let v = if let Some(h) = lower.strip_prefix("0x") {
        i64::from_str_radix(h, 16).ok()
    } else if let Some(o) = lower.strip_prefix("0o") {
        i64::from_str_radix(o, 8).ok()
    } else if let Some(b) = lower.strip_prefix("0b") {
        i64::from_str_radix(b, 2).ok()
    } else if lower.len() > 1 && lower.starts_with('0') && lower.chars().any(|c| c != '0') {
        None // int("012", 0) is an error
    } else {
        lower.parse().ok()
    };
    v.map(|x| if neg { -x } else { x })
}

/// `table_edit.check_range`.
pub fn check_range(f: &Field, value: &Val) -> Option<String> {
    let width = match f.kind.as_str() {
        "u8" => Some(1),
        "u16" => Some(2),
        "u32" | "s32" | "f32" => Some(4),
        _ => None,
    };
    let num = match value {
        Val::Int(i) => *i as f64,
        Val::Float(x) => *x,
        Val::Str(_) => 0.0,
    };
    if let Some(w) = width {
        let bits = w * 8;
        let (low, high): (i64, i64) = if f.kind == "s32" { (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1) } else { (0, (1i64 << bits) - 1) };
        if matches!(value, Val::Float(_)) && f.kind != "f32" {
            return Some(format!("{} is {}; {} is not an integer", f.name, f.kind, crate::json::py_float(num)));
        }
        if !(low as f64 <= num && num <= high as f64) {
            return Some(format!("{} is {}: use {low}..{high} (got {})", f.name, f.kind, val_repr(value)));
        }
    }
    if f.kind == "f32" && !num.is_finite() {
        return Some(format!("{} must be a finite number", f.name));
    }
    let span = f.spec.get("range").and_then(crate::json::Py::as_list)?;
    let num_of = |p: &crate::json::Py| match p {
        crate::json::Py::Int(i) => *i as f64,
        crate::json::Py::Float(x) => *x,
        _ => 0.0,
    };
    let (lo, hi) = (num_of(&span[0]), num_of(&span[1]));
    if !(lo <= num && num <= hi) {
        let show = |p: &crate::json::Py| match p {
            crate::json::Py::Float(x) => crate::json::py_float(*x),
            other => num_of(other).to_string(),
        };
        return Some(format!("{} must be between {} and {} (got {})", f.name, show(&span[0]), show(&span[1]), val_repr(value)));
    }
    None
}

pub struct GrowArgs {
    pub table: String,
    pub rows: usize,
    pub from_row: i64,
    pub at: i64,
    pub set: Vec<String>,
    pub pointer_offsets: Option<Vec<usize>>,
    pub row_size: Option<usize>,
    pub out: Option<std::path::PathBuf>,
    pub save_mod: bool,
}

/// `bxon_grow.py --table ...`; returns the lines Python prints.
pub fn grow_cli(root: &Path, a: &GrowArgs) -> Result<Vec<String>, String> {
    let schemas = Schemas::load(root)?;
    let src = root.join("game_data").join("packs").join(Path::new(&a.table.replace('\\', "/")).with_extension("bxon"));
    let table = Table::new(&schemas, &a.table, std::fs::read(&src).map_err(|e| format!("{}: {e}", src.shown()))?)?;
    let (row_size, ptrs) = match &a.pointer_offsets {
        Some(p) => {
            let mut p = p.clone();
            p.sort_unstable();
            p.dedup();
            (a.row_size.unwrap_or(table.row_size), p)
        }
        None => {
            let (rs, p) = pointer_offsets_from_schema(&schemas, &a.table)?;
            if let Some(r) = a.row_size.filter(|r| *r != rs) {
                return Err(format!("--row-size {r} contradicts the schema ({rs})"));
            }
            (rs, p)
        }
    };
    let before = table.raw.clone();
    let mut source_row = a.from_row;
    if source_row == -1
        && let Some(label) = table.schema.as_ref().and_then(|s| s.entry.get("label")).and_then(crate::json::Py::as_str)
            && let Ok(f) = table.field(label) {
                let f = f.clone();
                source_row = (0..table.len()).rev().find(|&i| table.read(i, &f).map(|v| !v.text().trim().is_empty()).unwrap_or(false)).map(|i| i as i64).unwrap_or(-1);
            }
    let mut grown = grow_table(&before, row_size, &ptrs, a.rows, source_row, a.at)?;
    let mut edited = HashSet::new();
    if !a.set.is_empty() {
        let mut editable = Table::new(&schemas, &a.table, grown.clone())?;
        let first_new = if a.at >= 0 { a.at as usize } else { editable.len() - a.rows };
        for spec in &a.set {
            let (name, value) = spec.split_once('=').ok_or_else(|| format!("--set wants FIELD=VALUE, got {}", py_repr_str(spec)))?;
            let f = editable.field(name.trim())?.clone();
            if f.kind == "string" {
                return Err(format!("{name} is a string field; edit the text bank / use tools/text_tool.py"));
            }
            let number = if f.kind == "f32" {
                value.trim().parse::<f64>().ok().map(Val::Float)
            } else {
                py_int0(value).map(Val::Int)
            }
            .ok_or_else(|| format!("{name} is {}; {} is not a number", f.kind, py_repr_str(value)))?;
            if let Some(p) = check_range(&f, &number) {
                return Err(p);
            }
            for row in first_new..first_new + a.rows {
                editable.write(row, &f, &number)?;
            }
            edited.insert(f.offset & !3);
        }
        grown = editable.raw;
    }
    let s = verify_growth(&before, &grown, row_size, &ptrs, a.rows, source_row, &edited, a.at)?;
    let parsed = crate::bxon::Bxon::parse(&grown)?;
    let mut lines = vec![format!(
        "{}: {} -> {} rows, {} -> {} bytes, {} string blocks re-parse",
        a.table,
        s.rows_before,
        s.rows_after,
        group(s.bytes_before),
        group(s.bytes_after),
        parsed.strings.len()
    )];
    let added = Table::new(&schemas, &a.table, grown.clone())?;
    let first_new = if a.at >= 0 { a.at as usize } else { added.len() - a.rows };
    if let Some(label) = added.schema.as_ref().and_then(|s| s.entry.get("label")).and_then(crate::json::Py::as_str)
        && let Ok(f) = added.field(label)
            && let Ok(v) = added.read(first_new, &f.clone()) {
                lines.push(format!("  new row {first_new}: {}", val_repr(&v)));
            }
    if let Some(out) = &a.out {
        std::fs::create_dir_all(out.parent().unwrap_or(Path::new("."))).map_err(|e| e.to_string())?;
        std::fs::write(out, &grown).map_err(|e| e.to_string())?;
        lines.push(format!("  wrote {}", out.shown()));
    }
    if a.save_mod {
        let (pack, member) = crate::modfs::pack_of(&a.table);
        let work = root.join("build").join("staged").join("bxon_grow");
        std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        std::fs::write(work.join(&member), &grown).map_err(|e| e.to_string())?;
        let info = crate::modfs::stage_member(root, &pack, &member, &grown, &root.join("mod"), Some(&work))?;
        lines.push(format!("  staged {member} in {pack}: {} -> {} bytes", group(info.original_size as usize), group(info.size)));
        let rel = info.mod_file.strip_prefix(root).unwrap_or(&info.mod_file).to_string_lossy().into_owned();
        lines.push(format!("  -> {}", if cfg!(windows) { rel.replace('/', "\\") } else { rel }));
        lines.push("  export with: dqxi tool export_mod --target 3ds   (a grown pack may not fit its RomFS slot, so Luma only works if it does)".into());
    }
    if a.out.is_none() && !a.save_mod {
        lines.push("  (no --out / --save-mod: nothing written)".into());
    }
    Ok(lines)
}
