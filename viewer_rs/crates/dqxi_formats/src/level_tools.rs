//! The Level Editor's separate level tools (RP3d part 2): ports of `tools/level_settings.py`,
//! `tools/level_music.py`, `tools/collision_gen.py` and `tools/new_map.py`. Each `cmd_*` takes the argument
//! list of the Python `main` and returns what it prints; `Exit` stands for `SystemExit`, argparse errors and
//! uncaught exceptions (see `tools.rs`).

use crate::paths::Shown;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::json::{self, Py};
use crate::pack::{ascii_replace, Pack};
use crate::{extract, modfs, pyrepr};

/// How a Python tool ended other than by returning normally.
#[derive(Debug)]
pub enum Exit {
    /// `raise SystemExit("text")`: the text on stderr, exit code 1
    Sys(String),
    /// an argparse error (`usage: ...` + `error: text`), exit code 2
    Usage(String),
    /// an uncaught exception (Python prints a traceback), exit code 1
    Err(String),
    /// the tool printed this on stdout and returned this exit code (`return 1` from `main`)
    Code(String, i32),
}

pub type R<T> = Result<T, Exit>;

/// The message of a failed tool run, for a status line.
pub fn exit_text(e: &Exit) -> String {
    match e {
        Exit::Sys(m) | Exit::Usage(m) | Exit::Err(m) => m.clone(),
        Exit::Code(out, code) => out.lines().last().map(String::from).unwrap_or_else(|| format!("exit code {code}")),
    }
}

impl From<String> for Exit {
    fn from(s: String) -> Exit {
        Exit::Err(s)
    }
}

// ---------------------------------------------------------------------------------------------- Python semantics

/// Path text like Python's `str(WindowsPath)` (separators normalised).
pub fn pstr(p: &Path) -> String {
    let n: PathBuf = p.components().collect();
    n.shown()
}

/// `str(OSError)` of a failed open: `[Errno 2] No such file or directory: 'C:\\...'`.
pub fn os_error(e: &std::io::Error, p: &Path) -> String {
    let (no, msg) = match e.kind() {
        std::io::ErrorKind::NotFound => (2, "No such file or directory".to_string()),
        std::io::ErrorKind::PermissionDenied => (13, "Permission denied".to_string()),
        _ => (22, e.to_string()),
    };
    format!("[Errno {no}] {msg}: {}", pyrepr::str_repr(&pstr(p)))
}

pub fn read(p: &Path) -> R<Vec<u8>> {
    std::fs::read(p).map_err(|e| Exit::Err(os_error(&e, p)))
}

pub fn write(p: &Path, data: &[u8]) -> R<()> {
    std::fs::write(p, data).map_err(|e| Exit::Err(os_error(&e, p)))
}

/// `Path.write_text` (text mode: CRLF on Windows).
pub fn write_text(p: &Path, text: &str) -> R<()> {
    extract::write_text(p, text).map_err(|e| Exit::Err(os_error(&e, p)))
}

pub fn mkdirs(p: &Path) -> R<()> {
    std::fs::create_dir_all(p).map_err(|e| Exit::Err(os_error(&e, p)))
}

fn unpack_err(o: usize, n: usize, len: usize) -> Exit {
    Exit::Err(format!("unpack_from requires a buffer of at least {} bytes for unpacking {n} bytes at offset {o} (actual buffer size is {len})", o + n))
}

pub fn u8at(d: &[u8], o: usize) -> R<u8> {
    d.get(o).copied().ok_or_else(|| Exit::Err("index out of range".into()))
}
pub fn u16at(d: &[u8], o: usize) -> R<u16> {
    d.get(o..o.wrapping_add(2)).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(|| unpack_err(o, 2, d.len()))
}
pub fn u32at(d: &[u8], o: usize) -> R<u32> {
    d.get(o..o.wrapping_add(4)).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| unpack_err(o, 4, d.len()))
}
pub fn i32at(d: &[u8], o: usize) -> R<i32> {
    Ok(u32at(d, o)? as i32)
}
pub fn f32at(d: &[u8], o: usize) -> R<f32> {
    Ok(f32::from_bits(u32at(d, o)?))
}

/// `(a + b) & 0xFFFFFFFF` (self-relative pointers).
pub fn wrap(a: usize, b: u32) -> usize {
    ((a as u64 + b as u64) & 0xFFFF_FFFF) as usize
}

/// An offset plus a signed displacement; a negative result is an error here (Python would index from the end).
fn add_signed(a: usize, b: i64) -> R<usize> {
    let v = a as i64 + b;
    if v < 0 { Err(Exit::Err("negative offset".into())) } else { Ok(v as usize) }
}

/// `data[at:at + 24].split(b"\0")[0].decode("ascii", "replace")`.
pub fn name24(d: &[u8], at: usize) -> String {
    let s = &d[at.min(d.len())..(at + 24).min(d.len())];
    let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
    ascii_replace(&s[..end])
}

/// Python 3.12 `sum()` of floats (Neumaier compensated summation; the start value 0 is an int).
pub fn py_sum(xs: impl IntoIterator<Item = f64>) -> f64 {
    let mut it = xs.into_iter();
    let Some(mut f) = it.next() else { return 0.0 };
    f += 0.0;
    let mut c = 0.0f64;
    for x in it {
        let t = f + x;
        if f.abs() >= x.abs() {
            c += (f - t) + x;
        } else {
            c += (x - t) + f;
        }
        f = t;
    }
    if c != 0.0 && c.is_finite() {
        f += c;
    }
    f
}

/// Python `round(x, n)` (correctly rounded, half to even on the exact value).
pub fn py_round(x: f64, n: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let v: f64 = pyrepr::fixed(x, n).parse().unwrap_or(x);
    if v == 0.0 { 0.0f64.copysign(x) } else { v }
}

/// Python float `x // y`.
pub fn py_floordiv(vx: f64, wx: f64) -> f64 {
    let mut m = vx % wx;
    let mut div = (vx - m) / wx;
    if m != 0.0
        && (wx < 0.0) != (m < 0.0) {
            m += wx;
            div -= 1.0;
        }
    let _ = m;
    if div != 0.0 {
        let mut fd = div.floor();
        if div - fd > 0.5 {
            fd += 1.0;
        }
        fd
    } else {
        0.0f64.copysign(vx / wx)
    }
}

/// Python `float(text)`.
pub fn py_float(t: &str) -> Option<f64> {
    let s = t.trim();
    if s.is_empty() || s.starts_with('_') || s.ends_with('_') || s.contains("__") {
        return None;
    }
    Py::Str(s.to_string()).as_float()
}

/// Python `int(text)` (base 10).
pub fn py_int(t: &str) -> Option<i64> {
    let s = t.trim();
    let (neg, body) = match s.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    if body.is_empty() || body.starts_with('_') || body.ends_with('_') || body.contains("__") {
        return None;
    }
    let digits: String = body.chars().filter(|&c| c != '_').collect();
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let v: i64 = digits.parse().ok()?;
    Some(if neg { -v } else { v })
}

/// Python truthiness of a JSON value.
pub fn truthy(v: &Py) -> bool {
    match v {
        Py::Null => false,
        Py::Bool(b) => *b,
        Py::Int(i) => *i != 0,
        Py::Float(f) => *f != 0.0,
        Py::Str(s) => !s.is_empty(),
        Py::List(l) => !l.is_empty(),
        Py::Dict(d) => !d.is_empty(),
    }
}

// ---------------------------------------------------------------------------------------------- argparse

/// A small argparse: positionals in order, `--option value`, `--flag`.
pub struct Args {
    pub pos: Vec<String>,
    pub opts: HashMap<String, Vec<String>>,
    pub flags: HashSet<String>,
}

impl Args {
    /// `takes`: options with their number of values; `flags`: options without one.
    pub fn parse(args: &[String], takes: &[(&str, usize)], flags: &[&str]) -> R<Args> {
        let mut out = Args { pos: vec![], opts: HashMap::new(), flags: HashSet::new() };
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            let (key, inline) = match a.split_once('=') {
                Some((k, v)) if a.starts_with("--") => (k.to_string(), Some(v.to_string())),
                _ => (a.clone(), None),
            };
            if let Some(&(_, n)) = takes.iter().find(|(k, _)| *k == key) {
                let mut vals = vec![];
                if let Some(v) = inline {
                    vals.push(v);
                } else {
                    for _ in 0..n {
                        i += 1;
                        match args.get(i) {
                            Some(v) if !(v.starts_with("--") || (v.starts_with('-') && v.len() > 1 && py_float(v).is_none())) => vals.push(v.clone()),
                            _ => {
                                return Err(Exit::Usage(format!(
                                    "argument {key}: expected {}",
                                    if n == 1 { "one argument".to_string() } else { format!("{n} arguments") }
                                )))
                            }
                        }
                    }
                }
                out.opts.insert(key, vals);
            } else if flags.contains(&key.as_str()) {
                out.flags.insert(key);
            } else if a.starts_with("--") || (a.starts_with('-') && a.len() > 1 && py_float(a).is_none()) {
                return Err(Exit::Usage(format!("unrecognized arguments: {a}")));
            } else {
                out.pos.push(a.clone());
            }
            i += 1;
        }
        Ok(out)
    }
    pub fn opt(&self, k: &str) -> Option<&str> {
        self.opts.get(k).and_then(|v| v.first()).map(String::as_str)
    }
    pub fn flag(&self, k: &str) -> bool {
        self.flags.contains(k)
    }
    pub fn int(&self, k: &str) -> R<Option<i64>> {
        match self.opt(k) {
            None => Ok(None),
            Some(v) => py_int(v).map(Some).ok_or_else(|| Exit::Usage(format!("argument {k}: invalid int value: {}", pyrepr::str_repr(v)))),
        }
    }
    pub fn float(&self, k: &str) -> R<Option<f64>> {
        match self.opt(k) {
            None => Ok(None),
            Some(v) => py_float(v).map(Some).ok_or_else(|| Exit::Usage(format!("argument {k}: invalid float value: {}", pyrepr::str_repr(v)))),
        }
    }
    pub fn floats(&self, k: &str) -> R<Option<Vec<f64>>> {
        match self.opts.get(k) {
            None => Ok(None),
            Some(vs) => vs
                .iter()
                .map(|v| py_float(v).ok_or_else(|| Exit::Usage(format!("argument {k}: invalid float value: {}", pyrepr::str_repr(v)))))
                .collect::<R<Vec<f64>>>()
                .map(Some),
        }
    }
    /// A `type=Path` option: relative paths are taken from the project root (the tools run there).
    pub fn path(&self, root: &Path, k: &str) -> Option<PathBuf> {
        self.opt(k).map(|v| abs(root, v))
    }
    pub fn choice(&self, index: usize, name: &str, choices: &[&str]) -> R<String> {
        match self.pos.get(index) {
            None => Err(Exit::Usage(format!("the following arguments are required: {name}"))),
            Some(c) if choices.contains(&c.as_str()) => Ok(c.clone()),
            Some(c) => Err(Exit::Usage(format!(
                "argument {name}: invalid choice: {} (choose from {})",
                pyrepr::str_repr(c),
                choices.iter().map(|c| pyrepr::str_repr(c)).collect::<Vec<_>>().join(", ")
            ))),
        }
    }
}

/// `Path(text)` used from the project root.
pub fn abs(root: &Path, text: &str) -> PathBuf {
    let p = PathBuf::from(text);
    if p.is_absolute() { p } else { root.join(p) }
}

// ---------------------------------------------------------------------------------------------- packs and tables

/// `_member(pack_path, member)`: a member's bytes, None when the pack or member is missing.
pub fn member_of(pack_path: &Path, member: &str) -> R<Option<Vec<u8>>> {
    if !pack_path.is_file() {
        return Ok(None);
    }
    let p = Pack::parse(&read(pack_path)?)?;
    Ok(p.entries.iter().find(|e| e.name == member).map(|e| p.data(e).to_vec()))
}

pub const LM_BASE: usize = 0x2C;
pub const LM_ROW: usize = 28;
const UI_PACKS: [&str; 3] = ["common_2d", "common_2way", "common_3d"];

fn no_mod(root: &Path) -> PathBuf {
    root.join("build").join("__no_mod__")
}

/// `level_settings.level_map_bytes`: the mod's staged syscmn/level_map, else retail.
pub fn level_map_bytes(root: &Path, m: &Path) -> R<Vec<u8>> {
    match member_of(&m.join("romfs").join("syscmn.pack"), "level_map.bxon")? {
        Some(d) if !d.is_empty() => Ok(d),
        _ => read(&root.join("game_data").join("packs").join("syscmn").join("level_map.bxon")),
    }
}

/// `level_settings.ui_bytes`: ui_map_param of a ui pack (mod first).
pub fn ui_bytes(root: &Path, m: &Path, pk: &str) -> R<Option<Vec<u8>>> {
    match member_of(&m.join("romfs").join("ui").join(format!("{pk}.pack")), "ui_map_param.bxon")? {
        Some(d) if !d.is_empty() => Ok(Some(d)),
        _ => member_of(&root.join("game_data").join("romfs").join("ui").join(format!("{pk}.pack")), "ui_map_param.bxon"),
    }
}

/// `level_settings.map_id`: the level_map row of a level.
pub fn map_id(lm: &[u8], level: &str) -> R<usize> {
    for i in 0..1454 {
        let base = LM_BASE + i * LM_ROW;
        let at = wrap(base, u32at(lm, base)?);
        if at < lm.len() && name24(lm, at) == level {
            return Ok(i);
        }
    }
    Err(Exit::Sys(format!("{level} has no row in syscmn/level_map")))
}

/// `level_music.level_code`: the level name of a level_map row ("map N" past the table).
fn level_code(lm: &[u8], id: i64) -> R<String> {
    let base = LM_BASE as i64 + id * LM_ROW as i64;
    if base < 0 || base as usize + 4 > lm.len() {
        return Ok(format!("map {id}"));
    }
    let base = base as usize;
    let at = wrap(base, u32at(lm, base)?);
    Ok(if at < lm.len() { name24(lm, at) } else { format!("map {id}") })
}

/// `export_mod.stage_member` of bytes already written to `out`.
fn stage_into(root: &Path, pack_rel: &str, member: &str, data: &[u8], m: &Path, work: &Path) -> R<()> {
    modfs::stage_member(root, pack_rel, member, data, m, Some(work)).map(|_| ()).map_err(Exit::Err)
}

/// The editor's record of level_map edits (`editor_projects/level_map_overrides.json`, indent 1).
fn update_overrides(root: &Path, f: impl FnOnce(&mut Py)) -> R<()> {
    let ov_path = root.join("editor_projects").join("level_map_overrides.json");
    mkdirs(ov_path.parent().unwrap())?;
    let mut ov = match json::load_file(&ov_path) {
        Ok(v @ Py::Dict(_)) => v,
        _ => Py::dict(),
    };
    f(&mut ov);
    write_text(&ov_path, &json::dumps_with_indent(&ov, 1))
}

// ---------------------------------------------------------------------------------------------- level_settings

fn name_pointers(data: &[u8], row: usize, include_null: bool) -> R<Vec<(usize, usize)>> {
    let (count, ptr) = (u32at(data, 0x20)? as usize, u32at(data, 0x24)?);
    if row >= count {
        return Ok(vec![]);
    }
    let rows = wrap(0x24, ptr);
    let rec = rows + row * 24;
    let mut out = vec![];
    for half in [0usize, 8] {
        let (n, p) = (u32at(data, rec + half)?, u32at(data, rec + half + 4)?);
        let floors = wrap(rec + half + 4, p);
        for f in 0..(if n < 64 { n as usize } else { 0 }) {
            let fl = floors + f * 36;
            let (m, q) = (u32at(data, fl + 8)?, u32at(data, fl + 0xC)?);
            let ents = wrap(fl + 0xC, q);
            for e in 0..(if m < 64 { m as usize } else { 0 }) {
                let field = ents + e * 8 + 4;
                let rel = u32at(data, field)?;
                if rel != 0 {
                    out.push((field, wrap(field, rel)));
                } else if include_null {
                    out.push((field, 0));
                }
            }
        }
    }
    Ok(out)
}

fn utf16_at(d: &[u8], at: usize) -> String {
    let mut end = at;
    while end + 1 < d.len() && d[end..end + 2] != [0, 0] {
        end += 2;
    }
    let s = &d[at.min(d.len())..end.min(d.len())];
    let units: Vec<u16> = s.chunks(2).map(|c| if c.len() == 2 { u16::from_le_bytes([c[0], c[1]]) } else { 0xFFFD }).collect();
    let mut t: String = char::decode_utf16(units.iter().copied()).map(|r| r.unwrap_or('\u{FFFD}')).collect();
    if s.len() % 2 == 1 {
        t.pop();
        t.push('\u{FFFD}');
    }
    t
}

fn lm_row_name(lm: &[u8], idx: usize) -> Option<String> {
    let row = LM_BASE + idx * LM_ROW;
    if row + 4 > lm.len() {
        return None;
    }
    let rel = u32::from_le_bytes(lm[row..row + 4].try_into().ok()?);
    let at = (row as u32).wrapping_add(rel) as usize;
    if at >= lm.len() {
        return None;
    }
    let end = (at + 32).min(lm.len());
    let sl = &lm[at..end];
    let nul = sl.iter().position(|&c| c == 0).unwrap_or(sl.len());
    let s = String::from_utf8_lossy(&sl[..nul]).into_owned();
    (!s.is_empty()).then_some(s)
}

fn lm_count(lm: &[u8]) -> usize {
    if lm.len() >= 0x24 && &lm[..4] == b"BXON" {
        u32::from_le_bytes(lm[0x20..0x24].try_into().unwrap()) as usize
    } else {
        0
    }
}

fn bg_of_row(root: &Path, lm: &[u8], idx: usize, count: usize, code: &str) -> String {
    let row = LM_BASE + idx * LM_ROW;
    if row + 0x12 <= lm.len() {
        let bg_row = u16::from_le_bytes([lm[row + 0x10], lm[row + 0x11]]) as usize;
        if bg_row != 0xFFFF
            && bg_row < count
            && let Some(target) = lm_row_name(lm, bg_row)
            && (root.join("game_data/packs/3d/bg").join(&target).is_dir()
                || root.join("mod/romfs/3d/bg").join(format!("{target}.pack")).is_file())
        {
            return target;
        }
    }
    crate::level_write::bg_name(root, code)
}

fn settings_get(root: &Path, level: &str, m: &Path) -> R<Py> {
    let lm = level_map_bytes(root, m)?;
    let i = map_id(&lm, level)?;
    let count = lm_count(&lm);
    let row = LM_BASE + i * LM_ROW;
    let mut names: Vec<String> = vec![];
    if let Some(data) = ui_bytes(root, m, "common_3d")?.filter(|d| !d.is_empty()) {
        for (_f, at) in name_pointers(&data, i, false)? {
            let n = utf16_at(&data, at);
            if !names.contains(&n) {
                names.push(n);
            }
        }
    }
    let bg = bg_of_row(root, &lm, i, count, level);
    let mut shared: Vec<String> = vec![];
    for j in 0..count {
        if j == i {
            continue;
        }
        if let Some(other) = lm_row_name(&lm, j) {
            if bg_of_row(root, &lm, j, count, &other) == bg {
                shared.push(other);
            }
        }
    }
    let mut out = Py::dict();
    out.set("level", level)
        .set("map_id", i)
        .set("region", u8at(&lm, row + 4)?)
        .set("area", u8at(&lm, row + 5)?)
        .set("map_type", u8at(&lm, row + 6)?)
        .set("bg", bg.as_str())
        .set("bg_shared_with", shared);
    let first = names.first().cloned().unwrap_or_default();
    out.set("names", names).set("name", first);
    Ok(out)
}

fn set_name(root: &Path, level: &str, name: &str, m: &Path, work: &Path) -> R<usize> {
    let i = map_id(&level_map_bytes(root, m)?, level)?;
    let mut changed = 0;
    for pk in UI_PACKS {
        let mut data = ui_bytes(root, m, pk)?.ok_or_else(|| Exit::Err("cannot convert 'NoneType' object to bytearray".into()))?;
        let ptrs = name_pointers(&data, i, true)?;
        if ptrs.is_empty() {
            continue;
        }
        while data.len() % 4 != 0 {
            data.push(b'@');
        }
        let at = data.len();
        let mut payload: Vec<u8> = name.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        payload.extend_from_slice(&[0, 0]);
        while payload.len() % 4 != 0 {
            payload.push(b'@');
        }
        data.extend_from_slice(&payload);
        for (field, _old) in &ptrs {
            let v = ((at as i64 - *field as i64) & 0xFFFF_FFFF) as u32;
            data[*field..*field + 4].copy_from_slice(&v.to_le_bytes());
        }
        let out = work.join(format!("ui_map_param_{pk}.bxon"));
        write(&out, &data)?;
        stage_into(root, &format!("ui/{pk}.pack"), "ui_map_param.bxon", &data, m, &work.join("staged"))?;
        changed += ptrs.len();
    }
    Ok(changed)
}

fn set_row(root: &Path, level: &str, m: &Path, work: &Path, region: Option<i64>, area: Option<i64>, map_type: Option<i64>) -> R<Py> {
    let mut lm = level_map_bytes(root, m)?;
    let i = map_id(&lm, level)?;
    let row = LM_BASE + i * LM_ROW;
    if row + 6 >= lm.len() {
        return Err(Exit::Err("bytearray index out of range".into()));
    }
    if let Some(r) = region {
        lm[row + 4] = (r & 0xFF) as u8;
    }
    if let Some(a) = area {
        lm[row + 5] = (a & 0xFF) as u8;
    }
    if let Some(t) = map_type {
        lm[row + 6] = (t & 0xFF) as u8;
    }
    let out = work.join("level_map.bxon");
    write(&out, &lm)?;
    stage_into(root, "syscmn.pack", "level_map.bxon", &lm, m, &work.join("staged"))?;
    let (rg, ar, mt) = (lm[row + 4], lm[row + 5], lm[row + 6]);
    update_overrides(root, |ov| {
        let mut entry = match ov.get(level) {
            Some(e @ Py::Dict(_)) => e.clone(),
            _ => Py::dict(),
        };
        entry.set("region", rg).set("area", ar).set("map_type", mt);
        ov.set(level, entry);
    })?;
    let mut r = Py::dict();
    r.set("region", rg).set("area", ar).set("map_type", mt);
    Ok(r)
}

/// Lets `level` show the 3D room (model and collision) of `room`: `level_map` +0x10, in the mod.
pub fn set_room(root: &Path, level: &str, room: &str) -> Result<(), String> {
    let run = || -> R<()> {
        let m = root.join("mod");
        let mut lm = level_map_bytes(root, &m)?;
        let at = LM_BASE + map_id(&lm, level)? * LM_ROW + 0x10;
        let id = map_id(&lm, room)? as u16;
        lm[at..at + 2].copy_from_slice(&id.to_le_bytes());
        let work = root.join("build").join("level_settings").join(level);
        mkdirs(&work)?;
        stage_into(root, "syscmn.pack", "level_map.bxon", &lm, &m, &work.join("staged"))
    };
    run().map_err(|e| exit_text(&e))
}

/// Clone a shared 3D background pack onto a dedicated unused `3d/bg/<slot>.pack` slot (same
/// string length so FNV-1 pack member renaming succeeds) and repoint `level_map` row `+0x0E/+0x10`
/// so editing this room never affects sibling rooms sharing the old BG pack (e.g. Heliodor Well).
fn isolate_bg(root: &Path, level: &str, m: &Path, work: &Path) -> R<Py> {
    let mut lm = level_map_bytes(root, m)?;
    let i = map_id(&lm, level)?;
    let count = lm_count(&lm);
    let cur_bg = bg_of_row(root, &lm, i, count, level);
    let want_len = cur_bg.len();

    // Collect every BG pack already used by any level or already modified in mod/romfs/3d/bg/.
    let mut used_bgs: HashSet<String> = HashSet::new();
    for j in 0..count {
        if let Some(code) = lm_row_name(&lm, j) {
            used_bgs.insert(bg_of_row(root, &lm, j, count, &code));
        }
    }
    if let Ok(rd) = std::fs::read_dir(m.join("romfs").join("3d").join("bg")) {
        for e in rd.flatten() {
            if let Some(s) = e.file_name().to_string_lossy().strip_suffix(".pack") {
                used_bgs.insert(s.to_string());
            }
        }
    }

    // Read slot_info.json if present to prefer genuinely unused cutscene/spare slots (e.g. c001_010a).
    let slot_info: Option<Py> = std::fs::read_to_string(root.join("game_assets/maps/slot_info.json"))
        .ok()
        .and_then(|t| json::loads(&t).ok());
    let mut candidates: Vec<(u8, usize, String)> = vec![];
    for j in 0..count {
        let Some(code) = lm_row_name(&lm, j) else { continue };
        if code.len() != want_len || code == cur_bg {
            continue;
        }
        let pack_path = root.join("game_data/romfs/3d/bg").join(format!("{code}.pack"));
        if !pack_path.is_file() {
            continue;
        }
        // Must not be already staged or referenced as a BG by another row.
        let mut refs = 0usize;
        for k in 0..count {
            let r = LM_BASE + k * LM_ROW;
            if r + 0x12 <= lm.len() && [0x0E, 0x10].iter().any(|f| u16::from_le_bytes([lm[r + f], lm[r + f + 1]]) as usize == j) {
                refs += 1;
            }
        }
        if refs > 0 || m.join("romfs/3d/bg").join(format!("{code}.pack")).is_file() {
            continue;
        }
        let free_info = slot_info
            .as_ref()
            .and_then(|si| si.get(&code))
            .is_some_and(|v| v.get("free").and_then(|x| matches!(x, Py::Bool(true)).then_some(true)).is_some());
        let prio = if code == "c001_010a" {
            0
        } else if free_info && code.starts_with("c0") {
            1
        } else if free_info {
            2
        } else if code.starts_with("c0") && !used_bgs.contains(&code) {
            3
        } else {
            continue;
        };
        candidates.push((prio, j, code));
    }
    candidates.sort_by_key(|(p, j, _)| (*p, *j));
    let Some((_, slot_row, slot_code)) = candidates.first().cloned() else {
        return Err(Exit::Sys(format!("no free {want_len}-character 3d/bg slot available to isolate {cur_bg}")));
    };

    // Clone current BG pack (mod copy if present, else retail) with renamed members into slot_code.
    let mod_src = m.join("romfs/3d/bg").join(format!("{cur_bg}.pack"));
    let retail_src = root.join("game_data/romfs/3d/bg").join(format!("{cur_bg}.pack"));
    let src_bytes = if mod_src.is_file() { read(&mod_src)? } else { read(&retail_src)? };
    let renamed = crate::pack::rename_members(&src_bytes, &cur_bg, &slot_code).map_err(Exit::Err)?;
    let dst_pack = m.join("romfs/3d/bg").join(format!("{slot_code}.pack"));
    mkdirs(dst_pack.parent().unwrap())?;
    write(&dst_pack, &renamed)?;

    // Patch level_map row +0x0E and +0x10 (<HH) to slot_row and stage syscmn.pack.
    let row = LM_BASE + i * LM_ROW;
    let s16 = (slot_row as u16).to_le_bytes();
    lm[row + 0x0E..row + 0x10].copy_from_slice(&s16);
    lm[row + 0x10..row + 0x12].copy_from_slice(&s16);
    write(&work.join("level_map.bxon"), &lm)?;
    stage_into(root, "syscmn.pack", "level_map.bxon", &lm, m, &work.join("staged"))?;

    let mut out = settings_get(root, level, m)?;
    out.set("isolated_from", cur_bg.as_str()).set("isolated_to", slot_code.as_str()).set("slot_row", slot_row);
    Ok(out)
}

fn update(dst: &mut Py, src: Py) {
    if let Py::Dict(items) = src {
        for (k, v) in items {
            dst.set(&k, v);
        }
    }
}

/// `python -m tools.level_settings ...`
pub fn cmd_level_settings(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(args, &[("--mod", 1), ("--name", 1), ("--region", 1), ("--area", 1), ("--map-type", 1)], &[])?;
    let cmd = a.choice(0, "cmd", &["get", "set", "isolate-bg"])?;
    let level = a.pos.get(1).cloned().ok_or_else(|| Exit::Usage("the following arguments are required: level".into()))?;
    if a.pos.len() > 2 {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[2..].join(" "))));
    }
    let (region, area, map_type) = (a.int("--region")?, a.int("--area")?, a.int("--map-type")?);
    let m = a.path(root, "--mod").unwrap_or_else(|| root.join("mod"));
    if cmd == "get" {
        return Ok(json::dumps_compact(&settings_get(root, &level, &m)?, false) + "\n");
    }
    let work = root.join("build").join("level_settings").join(&level);
    mkdirs(&work)?;
    if cmd == "isolate-bg" {
        return Ok(json::dumps_compact(&isolate_bg(root, &level, &m, &work)?, false) + "\n");
    }
    let mut out = Py::dict();
    out.set("level", level.as_str());
    if let Some(name) = a.opt("--name") {
        if name.trim().is_empty() {
            return Err(Exit::Sys("the map name is empty".into()));
        }
        let n = set_name(root, &level, name, &m, &work)?;
        out.set("name_pointers", n);
    }
    if region.is_some() || area.is_some() || map_type.is_some() {
        update(&mut out, set_row(root, &level, &m, &work, region, area, map_type)?);
    }
    update(&mut out, settings_get(root, &level, &m)?);
    Ok(json::dumps_compact(&out, false) + "\n")
}

// ---------------------------------------------------------------------------------------------- rcb (collision)

pub struct RcbSection {
    pub header: usize,
    pub vertices: Vec<[f64; 3]>,
    pub triangles: Vec<[u16; 4]>,
}

/// `rcb_tool.sections`: every shape's vertices and triangles (fails like Python on a truncated file).
pub fn rcb_sections(d: &[u8]) -> R<Vec<RcbSection>> {
    let count = u32at(d, 0x30)? as usize;
    // rcb_tool.names: the string table must be readable
    let st = u32at(d, 0x48)? as usize;
    let n = u16at(d, 0x36)? as usize;
    for k in 0..n {
        let o = u32at(d, st + 4 * k)? as usize;
        if o > d.len() || !d[o..].contains(&0) {
            return Err(Exit::Err("subsection not found".into()));
        }
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = 0x54 + 96 * i;
        let (_a, b, va, ia) = (u32at(d, o)?, u32at(d, o + 4)?, u32at(d, o + 8)? as usize, u32at(d, o + 12)? as usize);
        let (nv, nt) = ((b >> 16) as usize, (b & 0xFFFF) as usize);
        let mut verts = Vec::with_capacity(nv);
        for k in 0..nv {
            let p = va + 12 * k;
            verts.push([f32at(d, p)? as f64, f32at(d, p + 4)? as f64, f32at(d, p + 8)? as f64]);
        }
        let mut tris = Vec::with_capacity(nt);
        for k in 0..nt {
            let p = ia + 8 * k;
            tris.push([u16at(d, p)?, u16at(d, p + 2)?, u16at(d, p + 4)?, u16at(d, p + 6)?]);
        }
        if d.len() < o + 96 {
            return Err(unpack_err(o, 96, d.len()));
        }
        out.push(RcbSection { header: o, vertices: verts, triangles: tris });
    }
    Ok(out)
}

pub fn generated_path(root: &Path, bg: &str, kind: &str) -> PathBuf {
    root.join("game_assets").join("maps").join(bg).join(format!("{bg}_{kind}.generated.rcb"))
}

/// `collision_gen.base_rcb` with Python's error text.
pub fn base_rcb(root: &Path, bg: &str, kind: &str) -> R<Vec<u8>> {
    let g = generated_path(root, bg, kind);
    if g.is_file() {
        return read(&g);
    }
    read(&root.join("game_data").join("packs").join("3d").join("bg").join(bg).join(format!("{bg}_{kind}.rcb")))
}

// ---------------------------------------------------------------------------------------------- level_music

const FM_ROW: usize = 6;
const SB_ROW: usize = 64;

pub const BG2D_NAMES: [&str; 65] = [
    "empty", "t0000_a", "t0000_b", "t0010_a", "t0020_a", "t0020_b", "t0030_a", "t0030_b", "t0040_a", "t0040_b", "t0050_a", "t0050_b", "t0060_a",
    "t0070_a", "t0080_a", "t0090_a", "t0100_a", "t0100_b", "t0110_a", "t0130_a", "t0140_a", "t0141_a", "t0150_a", "t0160_a", "t0170_a", "t0180_a",
    "t0181_a", "t0190_a", "t0200_a", "t0210_a", "t0230_a", "t0240_a", "t0250_a", "t0251_a", "t0252_a", "t0253_a", "t0260_a", "t0261_a", "t0262_a",
    "t0270_a", "t0270_b", "t0271_a", "t0290_a", "t0300_a", "t0310_a", "t0311_a", "t0320_a", "t0321_a", "t0340_a", "t0350_a", "t0360_a", "t0370_b",
    "t0371_a", "t0371_b", "t0380_b", "t0400_b", "t0400_a", "t0410_a", "t0420_a", "t0421_a", "t0430_a", "t0431_a", "t0440_a", "t0450_a", "t0460_a",
];

fn bgm_kind(c: &str) -> &'static str {
    match c {
        "B" => "battle",
        "F" => "field",
        "T" => "town",
        "D" => "dungeon",
        "E" => "event",
        "S" => "story",
        "W" => "world",
        "C" => "casino",
        "M" => "mini game",
        "J" => "jingle",
        "O" => "opening",
        "P" => "party",
        "R" => "ride",
        _ => "",
    }
}

/// An ordered counter (Python dict of counts: insertion order kept).
#[derive(Clone, Default, Debug)]
struct Counter<K: PartialEq + Clone>(Vec<(K, i64)>);

impl<K: PartialEq + Clone> Counter<K> {
    fn add(&mut self, k: K) {
        match self.0.iter_mut().find(|(x, _)| *x == k) {
            Some((_, n)) => *n += 1,
            None => self.0.push((k, 1)),
        }
    }
    fn get(&self, k: &K) -> i64 {
        self.0.iter().find(|(x, _)| x == k).map(|(_, n)| *n).unwrap_or(0)
    }
    /// keys sorted by count, most first (stable)
    fn by_count(&self) -> Vec<(K, i64)> {
        let mut v = self.0.clone();
        v.sort_by_key(|(_, n)| -n);
        v
    }
    /// `max(c.items(), key=count)[0]`: the first key with the highest count
    fn top(&self) -> Option<K> {
        let mut best: Option<&(K, i64)> = None;
        for e in &self.0 {
            if best.is_none_or(|b| e.1 > b.1) {
                best = Some(e);
            }
        }
        best.map(|b| b.0.clone())
    }
}

struct Music<'a> {
    root: &'a Path,
}

impl Music<'_> {
    fn work(&self) -> PathBuf {
        self.root.join("build").join("level_music")
    }

    fn table(&self, pack: &str, member: &str, m: Option<&Path>) -> R<Vec<u8>> {
        if let Some(m) = m
            && let Some(got) = member_of(&m.join("romfs").join(format!("{pack}.pack")), member)? {
                return Ok(got);
            }
        read(&self.root.join("game_data").join("packs").join(pack).join(member))
    }

    fn rows(d: &[u8]) -> R<(usize, usize)> {
        Ok((0x24 + u32at(d, 0x24)? as usize, u32at(d, 0x20)? as usize))
    }

    fn stage_table(&self, pack: &str, member: &str, data: &[u8], m: &Path) -> R<()> {
        let w = self.work();
        mkdirs(&w)?;
        write(&w.join(member), data)?;
        stage_into(self.root, &format!("{pack}.pack"), member, data, m, &w.join("staged"))
    }

    fn lm(&self, m: Option<&Path>) -> R<Vec<u8>> {
        level_map_bytes(self.root, m.map(Path::to_path_buf).as_deref().unwrap_or(&no_mod(self.root)))
    }

    fn areas(&self) -> Option<Py> {
        match json::load_file(&self.root.join("game_assets").join("maps").join("area_names.json")) {
            Ok(v) => Some(v),
            Err(_) => None,
        }
    }

    fn bgm_list(&self, refresh: bool) -> R<Py> {
        let ids = self.root.join("game_assets").join("audio").join("bgm_ids.json");
        if ids.is_file() && !refresh {
            return json::load_file(&ids).map_err(Exit::Err);
        }
        let d = read(&self.root.join("game_data").join("romfs").join("sound").join("SndProj-1-SYS.bcsar"))?;
        let mut blocks: HashMap<u16, u32> = HashMap::new();
        for i in 0..u16at(&d, 0x10)? as usize {
            blocks.insert(u16at(&d, 0x14 + 12 * i)?, u32at(&d, 0x18 + 12 * i)?);
        }
        let base = *blocks.get(&0x2001).ok_or_else(|| Exit::Err("8193".into()))? as usize + 8;
        let mut refs: HashMap<u16, usize> = HashMap::new();
        for i in 0..8 {
            refs.insert(u16at(&d, base + 8 * i)?, base + u32at(&d, base + 8 * i + 4)? as usize);
        }
        let tab = |t: usize| -> R<Vec<usize>> { (0..u32at(&d, t)? as usize).map(|i| Ok(t + u32at(&d, t + 4 + 8 * i + 4)? as usize)).collect() };
        let sounds = tab(*refs.get(&0x2100).ok_or_else(|| Exit::Err("8448".into()))?)?;
        let files = tab(*refs.get(&0x2106).ok_or_else(|| Exit::Err("8454".into()))?)?;
        let fname = |fid: usize| -> R<String> {
            if fid >= files.len() {
                return Ok(String::new());
            }
            let e = files[fid];
            if u16at(&d, e)? != 0x220D {
                return Ok(String::new());
            }
            let loc = e + u32at(&d, e + 4)? as usize;
            let s = &d[loc.min(d.len())..(loc + 96).min(d.len())];
            Ok(ascii_replace(&s[..s.iter().position(|&b| b == 0).unwrap_or(s.len())]))
        };
        let sb = self.table("syscmn", "sound_bgm.bxon", None)?;
        let (st, n) = Self::rows(&sb)?;
        let mut seconds: HashMap<String, Py> = HashMap::new();
        let ost = self.root.join("game_assets").join("audio").join("ost.json");
        if ost.is_file() {
            let doc = json::load_file(&ost).map_err(Exit::Err)?;
            for t in doc.get("bgm").and_then(Py::as_list).unwrap_or(&[]) {
                let name = t.get("name").and_then(Py::as_str).ok_or_else(|| Exit::Err("'name'".into()))?;
                seconds.insert(name.to_string(), t.get("seconds").cloned().unwrap_or(Py::Null));
            }
        }
        let mut out = vec![];
        for i in 0..n {
            let sid = u32at(&sb, st + 8 * i)?;
            if sid == 0xFFFF_FFFF || sid >> 24 != 1 {
                continue;
            }
            let idx = (sid & 0xFF_FFFF) as usize;
            let path = if idx < sounds.len() { fname(u32at(&d, sounds[idx])? as usize)? } else { String::new() };
            let stem = if path.is_empty() {
                format!("sound {idx}")
            } else {
                let name = path.rsplit(['/', '\\']).next().unwrap_or("");
                name.split('.').next().unwrap_or("").to_string()
            };
            let kind = if stem.starts_with("BGM_") { bgm_kind(stem.get(4..5).unwrap_or("")) } else { "" };
            let mut e = Py::dict();
            e.set("id", i).set("file", stem.as_str()).set("kind", kind).set("seconds", seconds.get(&stem).cloned().unwrap_or(Py::Null));
            e.set(
                "wav",
                if stem.starts_with("BGM_") || stem.starts_with("ME_") {
                    Py::Str(format!("game_assets/audio/romfs/sound/str/{stem}.dspadpcm.wav"))
                } else {
                    Py::Null
                },
            );
            out.push(e);
        }
        let out = Py::List(out);
        mkdirs(ids.parent().unwrap())?;
        write_text(&ids, &json::dumps_with_indent(&out, 1))?;
        Ok(out)
    }

    fn lists(param: &[u8], area: usize) -> R<Vec<(usize, usize)>> {
        let base = 0x2C + 12 * area;
        let (n, rel) = (u32at(param, base)?, i32at(param, base + 4)?);
        let arr = add_signed(base + 4, rel as i64)?;
        let mut out = vec![];
        for k in 0..(if n < 64 { n as usize } else { 0 }) {
            let (c, r) = (u32at(param, arr + 8 * k)?, i32at(param, arr + 8 * k + 4)?);
            out.push((add_signed(arr + 8 * k + 4, r as i64)?, c as usize));
        }
        Ok(out)
    }

    fn level_rows(&self, m: Option<&Path>) -> R<Vec<(usize, String, u8)>> {
        let lm = self.lm(m)?;
        let mut out = Vec::with_capacity(1454);
        for i in 0..1454 {
            let base = LM_BASE + i * LM_ROW;
            let at = wrap(base, u32at(&lm, base)?);
            let name = if at < lm.len() { name24(&lm, at) } else { String::new() };
            out.push((i, name, u8at(&lm, base + 5)?));
        }
        Ok(out)
    }

    fn bgm_places(&self) -> R<HashMap<i64, Vec<String>>> {
        let Some(areas) = self.areas() else { return Ok(HashMap::new()) };
        let param = self.table("gamecmn", "level_BGM_param.bxon", None)?;
        let rf = self.table("gamecmn", "level_BGM_group_ref.bxon", None)?;
        let (rst, rn) = Self::rows(&rf)?;
        let mut seen: HashMap<i64, Counter<String>> = HashMap::new();
        let mut lists_of: HashMap<u8, Vec<(usize, usize)>> = HashMap::new();
        for (mid, name, area) in self.level_rows(None)? {
            if name.is_empty() || mid >= rn {
                continue;
            }
            let key: String = name.chars().take(4).collect();
            let place = match areas.get(&key) {
                Some(Py::Str(s)) if !s.is_empty() => s.clone(),
                _ => continue,
            };
            let lists = lists_of.entry(area).or_insert_with(|| Self::lists(&param, area as usize).unwrap_or_default());
            let lst = u8at(&rf, rst + mid)? as usize;
            if lst >= lists.len() {
                continue;
            }
            let (at, cnt) = lists[lst];
            if cnt == 0 {
                continue;
            }
            let mut bs: BTreeSet<u8> = [u8at(&param, at + 2)?, u8at(&param, at + 3)?].into_iter().collect();
            bs.remove(&0xFF);
            for b in bs {
                seen.entry(b as i64).or_default().add(place.clone());
            }
        }
        Ok(seen.into_iter().map(|(b, c)| (b, c.by_count().into_iter().map(|(p, _)| p).collect())).collect())
    }

    /// field_material row -> retail backgrounds whose collision uses it (cached in field_material_usage.json).
    fn usage(&self, refresh: bool) -> R<Vec<(i64, Vec<String>)>> {
        let path = self.root.join("game_assets").join("maps").join("field_material_usage.json");
        if path.is_file() && !refresh {
            let doc = json::load_file(&path).map_err(Exit::Err)?;
            let mut out = vec![];
            for (k, v) in doc.items() {
                let names = v.as_list().unwrap_or(&[]).iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
                out.push((py_int(k).ok_or_else(|| Exit::Err(format!("invalid literal for int() with base 10: {}", pyrepr::str_repr(k))))?, names));
            }
            return Ok(out);
        }
        let bg_dir = self.root.join("game_data").join("packs").join("3d").join("bg");
        let mut dirs: Vec<(String, PathBuf)> = std::fs::read_dir(&bg_dir)
            .map_err(|e| Exit::Err(os_error(&e, &bg_dir)))?
            .filter_map(|e| e.ok())
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
            .collect();
        dirs.sort_by_key(|(n, _)| n.to_lowercase());
        let found: Vec<Vec<(u16, String)>> = extract::par_in_order(&dirs, |(name, d)| {
            let mut got = vec![];
            for kind in ["chit", "yhit", "vhit"] {
                let f = d.join(format!("{name}_{kind}.rcb"));
                if !f.is_file() {
                    continue;
                }
                let Ok(data) = std::fs::read(&f) else { continue };
                let Ok(secs) = rcb_sections(&data) else { continue };
                for s in secs {
                    for t in s.triangles {
                        got.push((t[3], name.clone()));
                    }
                }
            }
            got
        });
        let mut used: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
        for (attr, name) in found.into_iter().flatten() {
            used.entry(attr as i64).or_default().insert(name);
        }
        let out: Vec<(i64, Vec<String>)> = used.into_iter().map(|(k, v)| (k, v.into_iter().collect())).collect();
        let doc = Py::Dict(out.iter().map(|(k, v)| (k.to_string(), Py::from(v.clone()))).collect());
        write_text(&path, &json::dumps_compact(&doc, true))?;
        Ok(out)
    }

    /// retail 3D stage -> {2D backdrop index: count}
    fn pairs(&self) -> R<Vec<(i64, Counter<i64>)>> {
        let mut out: Vec<(i64, Counter<i64>)> = vec![];
        let mut add = |stage: i64, b2: i64| match out.iter_mut().find(|(s, _)| *s == stage) {
            Some((_, c)) => c.add(b2),
            None => {
                let mut c = Counter::default();
                c.add(b2);
                out.push((stage, c));
            }
        };
        let fm = self.table("gamecmn", "field_material.bxon", None)?;
        let (st, n) = Self::rows(&fm)?;
        for i in 0..n {
            let (stage, b2) = (u16at(&fm, st + FM_ROW * i)?, u8at(&fm, st + FM_ROW * i + 2)?);
            if stage != 0 && stage != 0xFFFF && (b2 as usize) < BG2D_NAMES.len() {
                add(stage as i64, b2 as i64);
            }
        }
        let sb = self.table("gamecmn", "scenario_battle.bxon", None)?;
        let (st, n) = Self::rows(&sb)?;
        for i in 0..n {
            let (stage, b2) = (u16at(&sb, st + SB_ROW * i + 0x26)?, u8at(&sb, st + SB_ROW * i + 0x2C)?);
            if stage != 0 && stage != 0xFFFF && (b2 as usize) < BG2D_NAMES.len() {
                add(stage as i64, b2 as i64);
            }
        }
        Ok(out)
    }

    fn bg2d_for_stage(pairs: &[(i64, Counter<i64>)], stage: i64) -> Option<i64> {
        pairs.iter().find(|(s, _)| *s == stage).and_then(|(_, c)| c.top())
    }

    fn stages(&self, m: Option<&Path>) -> R<Py> {
        let fm = self.table("gamecmn", "field_material.bxon", m)?;
        let (st, n) = Self::rows(&fm)?;
        let mut count: BTreeMap<i64, i64> = BTreeMap::new();
        for i in 0..n {
            let bg = u16at(&fm, st + FM_ROW * i)?;
            if bg != 0 && bg != 0xFFFF {
                *count.entry(bg as i64).or_default() += 1;
            }
        }
        let sb = self.table("gamecmn", "scenario_battle.bxon", m)?;
        let (sst, sn) = Self::rows(&sb)?;
        for i in 0..sn {
            let bg = u16at(&sb, sst + SB_ROW * i + 0x26)?;
            if bg != 0 && bg != 0xFFFF {
                *count.entry(bg as i64).or_default() += 1;
            }
        }
        let areas = self.areas().unwrap_or_else(Py::dict);
        let mut place_of: Vec<(i64, Counter<String>)> = vec![];
        for (row, bgs) in self.usage(false)? {
            if row < 0 || row as usize >= n {
                continue;
            }
            let bg = u16at(&fm, st + FM_ROW * row as usize)? as i64;
            for b in bgs {
                let short: String = b.chars().take(4).collect();
                let name = [areas.get(&b), areas.get(&short)].into_iter().flatten().find(|v| truthy(v)).cloned();
                if let Some(Py::Str(name)) = name {
                    match place_of.iter_mut().find(|(k, _)| *k == bg) {
                        Some((_, c)) => c.add(name),
                        None => {
                            let mut c = Counter::default();
                            c.add(name);
                            place_of.push((bg, c));
                        }
                    }
                }
            }
        }
        let lm = self.lm(m)?;
        let pairs = self.pairs()?;
        let mut out = vec![];
        for (k, v) in count {
            let places = place_of.iter().find(|(b, _)| *b == k).map(|(_, c)| c.by_count()).unwrap_or_default();
            let mut e = Py::dict();
            e.set("id", k).set("level", level_code(&lm, k)?).set("uses", v);
            e.set("place", places.first().map(|p| Py::Str(p.0.clone())).unwrap_or(Py::Null));
            e.set("places", places.iter().take(4).map(|p| p.0.clone()).collect::<Vec<_>>());
            e.set("bg2d", Self::bg2d_for_stage(&pairs, k).map(Py::Int).unwrap_or(Py::Null));
            out.push(e);
        }
        Ok(Py::List(out))
    }

    fn bg2d_list(&self, m: Option<&Path>) -> R<Py> {
        let pairs = self.pairs()?;
        let mut by_bg: HashMap<i64, Vec<i64>> = HashMap::new();
        for (stage, c) in &pairs {
            for (b2, _) in &c.0 {
                by_bg.entry(*b2).or_default().push(*stage);
            }
        }
        let st = self.stages(m)?;
        let st: Vec<&Py> = st.as_list().unwrap_or(&[]).iter().collect();
        let folder = self.root.join("game_data").join("romfs").join("2d").join("battle2").join("background");
        let listing: Vec<String> = std::fs::read_dir(&folder).map(|r| r.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        let mut out = vec![];
        for (i, name) in BG2D_NAMES.iter().enumerate() {
            let i = i as i64;
            let mut pair = by_bg.get(&i).cloned().unwrap_or_default();
            pair.sort_by_key(|k| -pairs.iter().find(|(s, _)| s == k).map(|(_, c)| c.get(&i)).unwrap_or(0));
            // `{s["id"]: s}`: the last stage entry with that id
            let find = |k: i64| st.iter().rev().find(|s| s.get("id").and_then(Py::as_int) == Some(k)).copied();
            let place = pair.iter().filter_map(|&k| find(k)).find_map(|s| s.get("place").filter(|p| truthy(p)).cloned()).unwrap_or(Py::Null);
            let (stem, letter) = name.rsplit_once('_').unwrap_or(("", name));
            let mut files: Vec<String> = if i == 0 {
                vec![]
            } else {
                let (pre, suf) = (format!("{stem}_").to_lowercase(), format!("{letter}.bch").to_lowercase());
                listing
                    .iter()
                    .filter(|f| {
                        let l = f.to_lowercase();
                        l.chars().count() == pre.chars().count() + 1 + suf.chars().count() && l.starts_with(&pre) && l.ends_with(&suf)
                    })
                    .cloned()
                    .collect()
            };
            files.sort();
            let mut e = Py::dict();
            e.set("id", i).set("name", *name).set("stages", pair.iter().take(4).copied().collect::<Vec<i64>>()).set("place", place).set("files", files);
            out.push(e);
        }
        Ok(Py::List(out))
    }

    fn chit(&self, level: &str) -> R<(String, Vec<u8>)> {
        let bg = crate::level_write::bg_name(self.root, level);
        let data = base_rcb(self.root, &bg, "chit")?;
        Ok((bg, data))
    }

    fn floor_attrs(data: &[u8]) -> R<Counter<u16>> {
        let mut out = Counter::default();
        for s in rcb_sections(data)? {
            let v = &s.vertices;
            for t in &s.triangles {
                let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
                if a.max(b).max(c) >= v.len() {
                    continue;
                }
                let (p, q, r) = (v[a], v[b], v[c]);
                let ny = (q[2] - p[2]) * (r[0] - p[0]) - (q[0] - p[0]) * (r[2] - p[2]);
                if ny > 1e-9 {
                    out.add(t[3]);
                }
            }
        }
        Ok(out)
    }

    fn get(&self, level: &str, m: &Path) -> R<Py> {
        let (bg, data) = match self.chit(level) {
            Ok(x) => x,
            Err(Exit::Sys(e)) | Err(Exit::Err(e)) => {
                let mut r = Py::dict();
                r.set("level", level).set("bg", Py::Null).set("floors", Py::List(vec![])).set("stage", Py::Null).set("bg2d", Py::Null);
                r.set("stage_level", Py::Null).set("no_3d_floor", true).set("why", e.chars().take(200).collect::<String>());
                return Ok(r);
            }
            Err(e) => return Err(e),
        };
        let fm = self.table("gamecmn", "field_material.bxon", Some(m))?;
        let (st, n) = Self::rows(&fm)?;
        let lm = self.lm(Some(m))?;
        let mut floors = vec![];
        for (attr, cnt) in Self::floor_attrs(&data)?.by_count() {
            let a = attr as usize;
            let stage = if a < n { Some(u16at(&fm, st + FM_ROW * a)? as i64) } else { None };
            let b2 = if a < n { Some(u8at(&fm, st + FM_ROW * a + 2)? as i64) } else { None };
            let mut f = Py::dict();
            f.set("attribute", attr).set("triangles", cnt).set("stage", stage.map(Py::Int).unwrap_or(Py::Null)).set("bg2d", b2.map(Py::Int).unwrap_or(Py::Null));
            f.set(
                "stage_level",
                match stage {
                    Some(s) if s != 0 && s != 0xFFFF => Py::Str(level_code(&lm, s)?),
                    _ => Py::Null,
                },
            );
            floors.push(f);
        }
        let main = floors.first().and_then(|f| f.get("stage").cloned()).unwrap_or(Py::Null);
        let b2 = floors.first().and_then(|f| f.get("bg2d").cloned()).unwrap_or(Py::Null);
        let stage_level = match main.as_int() {
            Some(s) if s != 0 && s != 0xFFFF => Py::Str(level_code(&lm, s)?),
            _ => Py::Null,
        };
        let mut r = Py::dict();
        r.set("level", level).set("bg", bg.as_str()).set("floors", Py::List(floors)).set("stage", main).set("bg2d", b2);
        r.set("stage_level", stage_level).set("generated_collision", generated_path(self.root, &bg, "chit").is_file());
        Ok(r)
    }

    fn set_stage(&self, level: &str, stage: i64, m: &Path, stage_files: bool, bg2d: Option<i64>) -> R<Py> {
        let bg2d = match bg2d {
            Some(b) => Some(b),
            None => Self::bg2d_for_stage(&self.pairs()?, stage),
        };
        let (bg, data) = self.chit(level)?;
        let mut fm = self.table("gamecmn", "field_material.bxon", Some(m))?;
        let retail = read(&self.root.join("game_data").join("packs").join("gamecmn").join("field_material.bxon"))?;
        let (st, n) = Self::rows(&fm)?;
        let used: HashSet<i64> = self.usage(false)?.into_iter().map(|(k, _)| k).collect();
        let mut attrs: Vec<u16> = Self::floor_attrs(&data)?.0.into_iter().map(|(k, _)| k).collect();
        attrs.sort();
        let row = |d: &[u8], s: usize, i: usize| d.get(s + FM_ROW * i..s + FM_ROW * (i + 1)).map(<[u8]>::to_vec).unwrap_or_else(|| d.get(s + FM_ROW * i..).map(<[u8]>::to_vec).unwrap_or_default());
        // free_rows: from the end, used by no retail collision and not taken by the mod yet
        let (rst, _) = Self::rows(&retail)?;
        let mut free: Vec<usize> = (1..n).rev().filter(|&i| !used.contains(&(i as i64)) && row(&fm, st, i) == row(&retail, rst, i)).collect();
        let stage16 = u16::try_from(stage).map_err(|_| Exit::Err("argument out of range".into()))?;
        let mut remap: Vec<(u16, usize)> = vec![];
        for a in attrs {
            let ai = a as usize;
            if ai >= n || u16at(&fm, st + FM_ROW * ai)? == 0xFFFF {
                continue;
            }
            if !used.contains(&(a as i64)) && row(&fm, st, ai) != row(&retail, st, ai) {
                fm[st + FM_ROW * ai..st + FM_ROW * ai + 2].copy_from_slice(&stage16.to_le_bytes());
                if let Some(b) = bg2d {
                    fm[st + FM_ROW * ai + 2] = u8::try_from(b).map_err(|_| Exit::Err("byte must be in range(0, 256)".into()))?;
                }
                remap.push((a, ai));
                continue;
            }
            if free.is_empty() {
                return Err(Exit::Sys("no free field_material row left (grow the table with tools/table_extend.py)".into()));
            }
            let r = free.remove(0);
            let src = fm[st + FM_ROW * ai..st + FM_ROW * (ai + 1)].to_vec();
            fm[st + FM_ROW * r..st + FM_ROW * (r + 1)].copy_from_slice(&src);
            fm[st + FM_ROW * r..st + FM_ROW * r + 2].copy_from_slice(&stage16.to_le_bytes());
            if let Some(b) = bg2d {
                fm[st + FM_ROW * r + 2] = u8::try_from(b).map_err(|_| Exit::Err("byte must be in range(0, 256)".into()))?;
            }
            remap.push((a, r));
        }
        let mut out = data.clone();
        let mut changed = 0;
        for s in rcb_sections(&data)? {
            let ia = u32at(&data, s.header + 12)? as usize;
            for (k, t) in s.triangles.iter().enumerate() {
                if let Some(&(_, to)) = remap.iter().find(|(a, _)| *a == t[3])
                    && to != t[3] as usize {
                        let o = ia + 8 * k + 6;
                        out[o..o + 2].copy_from_slice(&(to as u16).to_le_bytes());
                        changed += 1;
                    }
            }
        }
        let g = generated_path(self.root, &bg, "chit");
        mkdirs(g.parent().unwrap())?;
        write(&g, &out)?;
        let retail_y = self.root.join("game_data").join("packs").join("3d").join("bg").join(&bg).join(format!("{bg}_yhit.rcb"));
        let gy = generated_path(self.root, &bg, "yhit");
        if retail_y.is_file() && !gy.is_file() {
            write(&gy, &read(&retail_y)?)?;
        }
        self.stage_table("gamecmn", "field_material.bxon", &fm, m)?;
        if stage_files {
            for kind in ["chit", "yhit"] {
                let p = generated_path(self.root, &bg, kind);
                if p.is_file() {
                    stage_into(self.root, &format!("3d/bg/{bg}.pack"), &format!("{bg}_{kind}.rcb"), &read(&p)?, m, &self.work().join("staged"))?;
                }
            }
        }
        let mut res = self.get(level, m)?;
        res.set("remap", Py::Dict(remap.iter().map(|(k, v)| (k.to_string(), Py::from(*v))).collect()));
        res.set("triangles_changed", changed);
        Ok(res)
    }

    fn music_get(&self, level: &str, m: &Path) -> R<Py> {
        let param = self.table("gamecmn", "level_BGM_param.bxon", Some(m))?;
        let rf = self.table("gamecmn", "level_BGM_group_ref.bxon", Some(m))?;
        let (rst, _) = Self::rows(&rf)?;
        let rows = self.level_rows(Some(m))?;
        let Some((mid, _, area)) = rows.iter().find(|r| r.1 == level).cloned() else {
            return Err(Exit::Sys(format!("{level} has no row in syscmn/level_map")));
        };
        let lst = u8at(&rf, rst + mid)? as usize;
        let lists = Self::lists(&param, area as usize)?;
        let mut r = Py::dict();
        r.set("level", level).set("map_id", mid).set("area", area).set("list", lst);
        if lst >= lists.len() {
            r.set("entries", Py::List(vec![])).set("shared_with", Py::List(vec![]));
            return Ok(r);
        }
        let (at, cnt) = lists[lst];
        let opt = |v: i64, none: i64| if v == none { Py::Null } else { Py::Int(v) };
        let mut entries = vec![];
        for k in 0..cnt {
            let e = at + 8 * k;
            if e + 8 > param.len() {
                return Err(unpack_err(4, 4, param.len().saturating_sub(e)));
            }
            let (f1, f2) = (u16at(&param, e + 4)? as i64, u16at(&param, e + 6)? as i64);
            let mut x = Py::dict();
            x.set("chapter", opt(param[e] as i64, 0xFF)).set("stage", opt(param[e + 1] as i64, 0xFF)).set("day", param[e + 2]);
            x.set("night", opt(param[e + 3] as i64, 0xFF)).set("flag", opt(f1, 0xFFFF)).set("flag2", opt(f2, 0xFFFF));
            entries.push(x);
        }
        let mut shared = vec![];
        for (i, n, a) in &rows {
            if *a == area && u8at(&rf, rst + i)? as usize == lst && n != level && !n.is_empty() {
                shared.push(n.clone());
            }
        }
        let first = |k: &str| entries.first().and_then(|e| e.get(k).cloned()).unwrap_or(Py::Null);
        let (bgm, night) = (first("day"), first("night"));
        r.set("entries", Py::List(entries)).set("bgm", bgm).set("night", night).set("shared_with", shared);
        Ok(r)
    }

    fn music_set(&self, level: &str, m: &Path, bgm: i64, night: Option<i64>, default_only: bool) -> R<Py> {
        let info = self.music_get(level, m)?;
        let mut param = self.table("gamecmn", "level_BGM_param.bxon", Some(m))?;
        let area = info.get("area").and_then(Py::as_int).unwrap_or(0);
        let list = info.get("list").and_then(Py::as_int).unwrap_or(0);
        let lists = Self::lists(&param, area as usize)?;
        if list as usize >= lists.len() {
            return Err(Exit::Sys(format!("{level}: its music list {list} does not exist in area {area}")));
        }
        let (at, cnt) = lists[list as usize];
        for k in 0..(if default_only { 1 } else { cnt }) {
            let o = at + 8 * k;
            if o + 3 >= param.len() {
                return Err(Exit::Err("bytearray index out of range".into()));
            }
            param[o + 2] = (bgm & 0xFF) as u8;
            param[o + 3] = night.map(|n| (n & 0xFF) as u8).unwrap_or(0xFF);
        }
        self.stage_table("gamecmn", "level_BGM_param.bxon", &param, m)?;
        self.music_get(level, m)
    }

    fn scenario_get(&self, row: i64, m: &Path) -> R<Py> {
        let sb = self.table("gamecmn", "scenario_battle.bxon", Some(m))?;
        let (st, n) = Self::rows(&sb)?;
        if row >= n as i64 {
            return Err(Exit::Sys(format!("scenario_battle has {n} rows")));
        }
        let base = add_signed(st, SB_ROW as i64 * row)?;
        let stage = u16at(&sb, base + 0x26)? as i64;
        let lm = self.lm(Some(m))?;
        let mut monsters = vec![];
        if base + 8 <= sb.len() {
            let c0 = u32at(&sb, base)? as usize;
            let rel0 = i32at(&sb, base + 4)? as i64;
            if c0 > 0 && c0 <= 16 && let Ok(arr0) = add_signed(base + 4, rel0) {
                for k in 0..c0 {
                    let off = arr0 + k * 4;
                    if off + 4 > sb.len() {
                        break;
                    }
                    let mid = u16at(&sb, off)? as i64;
                    let cnt = u8at(&sb, off + 3)? as i64;
                    let mut me = Py::dict();
                    me.set("monster", mid).set("count", cnt.max(1));
                    monsters.push(me);
                }
            }
        }
        let mut r = Py::dict();
        r.set("row", row).set("stage", stage);
        r.set("stage_level", if stage != 0 && stage != 0xFFFF { Py::Str(level_code(&lm, stage)?) } else { Py::Null });
        r.set("bgm", u8at(&sb, base + 0x33)?).set("bg2d", u8at(&sb, base + 0x2C)?).set("monsters", Py::List(monsters));
        Ok(r)
    }

    fn scenario_set(&self, row: i64, m: &Path, stage: Option<i64>, bgm: Option<i64>, bg2d: Option<i64>, monsters: Option<&[(u16, u8)]>) -> R<Py> {
        let mut sb = self.table("gamecmn", "scenario_battle.bxon", Some(m))?;
        let (st, n) = Self::rows(&sb)?;
        if row >= n as i64 {
            return Err(Exit::Sys(format!("scenario_battle has {n} rows")));
        }
        let base = add_signed(st, SB_ROW as i64 * row)?;
        if base + 0x34 > sb.len() {
            return Err(Exit::Err("bytearray index out of range".into()));
        }
        if let Some(mobs) = monsters
            && !mobs.is_empty()
        {
            let old_c0 = u32at(&sb, base)? as usize;
            let old_rel0 = i32at(&sb, base + 4)? as i64;
            let new_c0 = mobs.len().min(8);
            if new_c0 <= old_c0 && let Ok(arr0) = add_signed(base + 4, old_rel0) && arr0 + new_c0 * 4 <= sb.len() {
                sb[base..base + 4].copy_from_slice(&(new_c0 as u32).to_le_bytes());
                for (k, &(mid, cnt)) in mobs.iter().take(new_c0).enumerate() {
                    let off = arr0 + k * 4;
                    sb[off..off + 2].copy_from_slice(&mid.to_le_bytes());
                    sb[off + 2] = 0;
                    sb[off + 3] = cnt.max(1);
                }
            } else {
                // Append a new 4-byte-per-slot monster array + `&&&&` delimiter at EOF and repoint (c0, rel0).
                while sb.len() % 4 != 0 {
                    sb.push(b'@');
                }
                let new_arr = sb.len();
                for &(mid, cnt) in mobs.iter().take(new_c0) {
                    sb.extend_from_slice(&mid.to_le_bytes());
                    sb.push(0);
                    sb.push(cnt.max(1));
                }
                sb.extend_from_slice(b"&&&&");
                let new_rel = (new_arr as i64 - (base + 4) as i64) as i32;
                sb[base..base + 4].copy_from_slice(&(new_c0 as u32).to_le_bytes());
                sb[base + 4..base + 8].copy_from_slice(&new_rel.to_le_bytes());
            }
        }
        let mut bg2d = bg2d;
        if let Some(s) = stage {
            let s16 = u16::try_from(s).map_err(|_| Exit::Err("argument out of range".into()))?;
            sb[base + 0x26..base + 0x28].copy_from_slice(&s16.to_le_bytes());
            if bg2d.is_none() {
                bg2d = Self::bg2d_for_stage(&self.pairs()?, s);
            }
        }
        if let Some(b) = bg2d {
            sb[base + 0x2C] = (b & 0xFF) as u8;
        }
        if let Some(b) = bgm {
            sb[base + 0x33] = (b & 0xFF) as u8;
        }
        self.stage_table("gamecmn", "scenario_battle.bxon", &sb, m)?;
        self.scenario_get(row, m)
    }
}

fn parse_scenario_monsters(s: &str) -> R<Vec<(u16, u8)>> {
    let mut out = vec![];
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (m, c) = part.split_once(':').unwrap_or((part, "1"));
        let mid = py_int(m).ok_or_else(|| Exit::Usage(format!("bad monster id {m:?}")))?;
        let cnt = py_int(c).ok_or_else(|| Exit::Usage(format!("bad monster count {c:?}")))?;
        out.push((mid.clamp(0, 65535) as u16, cnt.clamp(1, 8) as u8));
    }
    Ok(out)
}

/// `python -m tools.level_music ...`
pub fn cmd_level_music(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(
        args,
        &[("--mod", 1), ("--stage", 1), ("--bgm", 1), ("--bg2d", 1), ("--night", 1), ("--monsters", 1)],
        &["--no-stage", "--refresh", "--default-only"],
    )?;
    let cmd = a.choice(
        0,
        "cmd",
        &["bgm-list", "bg2d-list", "stages", "get", "set-stage", "scenario-get", "scenario-set", "usage", "music-get", "music-set"],
    )?;
    if a.pos.len() > 2 {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[2..].join(" "))));
    }
    let (stage, bgm, bg2d, night) = (a.int("--stage")?, a.int("--bgm")?, a.int("--bg2d")?, a.int("--night")?);
    let monsters = a.opt("--monsters").map(parse_scenario_monsters).transpose()?;
    let m = a.path(root, "--mod").unwrap_or_else(|| root.join("mod"));
    let mu = Music { root };
    let target = || a.pos.get(1).cloned().ok_or_else(|| Exit::Err("NoneType target".into()));
    let row = || -> R<i64> {
        let t = target()?;
        py_int(&t).ok_or_else(|| Exit::Err(format!("invalid literal for int() with base 10: {}", pyrepr::str_repr(&t))))
    };
    let out = match cmd.as_str() {
        "bgm-list" => {
            let places = mu.bgm_places()?;
            let list = mu.bgm_list(a.flag("--refresh"))?;
            let mut out = vec![];
            for t in list.as_list().unwrap_or(&[]) {
                let mut t = t.clone();
                let id = t.get("id").and_then(Py::as_int).unwrap_or(i64::MIN);
                t.set("places", places.get(&id).map(|p| p.iter().take(4).cloned().collect::<Vec<_>>()).unwrap_or_default());
                out.push(t);
            }
            let out = Py::List(out);
            // the Audio page names its music tracks from this copy (kind + where each plays)
            let names = root.join("game_assets").join("audio").join("bgm_names.json");
            if let Some(dir) = names.parent() {
                std::fs::create_dir_all(dir).map_err(|e| Exit::Err(e.to_string()))?;
            }
            crate::extract::write_text(&names, &json::dumps_utf8_with_indent(&out, 1)).map_err(|e| Exit::Err(e.to_string()))?;
            out
        }
        "usage" => {
            let mut r = Py::dict();
            r.set("rows", mu.usage(a.flag("--refresh"))?.len());
            r
        }
        "bg2d-list" => mu.bg2d_list(Some(&m))?,
        "stages" => mu.stages(Some(&m))?,
        "get" => mu.get(&target()?, &m)?,
        "set-stage" => {
            let Some(s) = stage else { return Err(Exit::Sys("set-stage needs --stage".into())) };
            mu.set_stage(&target()?, s, &m, !a.flag("--no-stage"), bg2d)?
        }
        "music-get" => mu.music_get(&target()?, &m)?,
        "music-set" => {
            let Some(b) = bgm else { return Err(Exit::Sys("music-set needs --bgm".into())) };
            mu.music_set(&target()?, &m, b, night, a.flag("--default-only"))?
        }
        "scenario-get" => mu.scenario_get(row()?, &m)?,
        _ => mu.scenario_set(row()?, &m, stage, bgm, bg2d, monsters.as_deref())?,
    };
    Ok(json::dumps_compact(&out, false) + "\n")
}

// ---------------------------------------------------------------------------------------------- OBJ

/// `str.splitlines()`.
pub fn py_splitlines(s: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut start = 0;
    let b: Vec<(usize, char)> = s.char_indices().collect();
    let mut i = 0;
    while i < b.len() {
        let (at, c) = b[i];
        let brk = matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if brk {
            out.push(&s[start..at]);
            let mut next = at + c.len_utf8();
            if c == '\r' && i + 1 < b.len() && b[i + 1].1 == '\n' {
                next += 1;
                i += 1;
            }
            start = next;
        }
        i += 1;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// `str.split()` (any whitespace run).
pub fn py_split(s: &str) -> Vec<&str> {
    s.split(|c: char| c.is_whitespace() || matches!(c, '\x1c'..='\x1f')).filter(|p| !p.is_empty()).collect()
}

/// Python list indexing (`xs[i]`, negative from the end).
pub fn py_index<T: Copy>(xs: &[T], i: i64) -> R<T> {
    let j = if i < 0 { i + xs.len() as i64 } else { i };
    if j < 0 || j as usize >= xs.len() {
        return Err(Exit::Err("list index out of range".into()));
    }
    Ok(xs[j as usize])
}

pub struct Obj {
    pub verts: Vec<[f64; 3]>,
    pub uvs: Vec<[f64; 2]>,
    pub normals: Vec<[f64; 3]>,
    /// corners (v, vt, vn), -1 when absent; negative values beyond the list stay as Python leaves them
    pub tris: Vec<[[i64; 3]; 3]>,
}

/// `model_import.read_obj` of text (`errors="replace"` decoding is the caller's).
pub fn read_obj_text(text: &str, group: Option<&str>) -> R<Obj> {
    let mut o = Obj { verts: vec![], uvs: vec![], normals: vec![], tris: vec![] };
    let mut current = String::new();
    let fl = |t: &str| py_float(t).ok_or_else(|| Exit::Err(format!("could not convert string to float: {}", pyrepr::str_repr(t))));
    for line in py_splitlines(text) {
        let parts = py_split(line);
        if parts.is_empty() {
            continue;
        }
        match parts[0] {
            "v" if parts.len() >= 4 => o.verts.push([fl(parts[1])?, fl(parts[2])?, fl(parts[3])?]),
            "vt" if parts.len() >= 3 => o.uvs.push([fl(parts[1])?, fl(parts[2])?]),
            "vn" if parts.len() >= 4 => o.normals.push([fl(parts[1])?, fl(parts[2])?, fl(parts[3])?]),
            "o" | "g" if parts.len() >= 2 => current = parts[1].to_string(),
            "f" if parts.len() >= 4 && group.is_none_or(|g| g == current) => {
                let mut corners = vec![];
                for tok in &parts[1..] {
                    let f: Vec<&str> = tok.split('/').collect();
                    let idx = |text: &str, count: usize| -> R<i64> {
                        if text.is_empty() {
                            return Ok(-1);
                        }
                        let i = py_int(text).ok_or_else(|| Exit::Err(format!("invalid literal for int() with base 10: {}", pyrepr::str_repr(text))))?;
                        Ok(if i > 0 { i - 1 } else { count as i64 + i })
                    };
                    corners.push([
                        idx(f[0], o.verts.len())?,
                        idx(f.get(1).copied().unwrap_or(""), o.uvs.len())?,
                        idx(f.get(2).copied().unwrap_or(""), o.normals.len())?,
                    ]);
                }
                for k in 1..corners.len() - 1 {
                    o.tris.push([corners[0], corners[k], corners[k + 1]]);
                }
            }
            _ => {}
        }
    }
    Ok(o)
}

/// `path.read_text(encoding="utf-8", errors="replace")`.
pub fn read_text_replace(p: &Path) -> R<String> {
    let b = read(p)?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

// ---------------------------------------------------------------------------------------------- collision_gen

fn normal(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> [f64; 3] {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
}

type Tri = [[f64; 3]; 3];
type Quad = [[f64; 3]; 4];

/// `collision_gen.split_model`: floor triangles and wall quads.
fn split_model(verts: &[[f64; 3]], faces: &[[i64; 3]], wall_height: f64, floor_max: Option<f64>, floor_min: Option<f64>) -> R<(Vec<Tri>, Vec<Quad>)> {
    let mut floors = vec![];
    // key -> (y0, (x0, z0), (x1, z1)), Python dict order
    let mut walls: Vec<((u64, u64, u64, u64, i64), (f64, [f64; 2], [f64; 2]))> = vec![];
    let mut index: HashMap<(u64, u64, u64, u64, i64), usize> = HashMap::new();
    for f in faces {
        let (a, b, c) = (py_index(verts, f[0])?, py_index(verts, f[1])?, py_index(verts, f[2])?);
        let n = normal(a, b, c);
        let ln = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if ln < 1e-9 {
            continue;
        }
        let ny = n[1] / ln;
        if ny > 0.7 {
            let ys = [a[1], b[1], c[1]];
            let mx = if ys[1] > ys[0] { ys[1] } else { ys[0] };
            let mx = if ys[2] > mx { ys[2] } else { mx };
            let mn = if ys[1] < ys[0] { ys[1] } else { ys[0] };
            let mn = if ys[2] < mn { ys[2] } else { mn };
            if floor_max.is_some_and(|fm| mx > fm + 1e-4) {
                continue;
            }
            if floor_min.is_some_and(|fm| mn < fm - 1e-4) {
                continue;
            }
            floors.push([a, b, c]);
        } else if ny.abs() <= 0.7 {
            let pts = [a, b, c];
            let pairs = [(pts[0], pts[1]), (pts[0], pts[2]), (pts[1], pts[2])];
            let d2 = |p: &([f64; 3], [f64; 3])| (p.0[0] - p.1[0]) * (p.0[0] - p.1[0]) + (p.0[2] - p.1[2]) * (p.0[2] - p.1[2]);
            let mut best = pairs[0];
            for p in &pairs[1..] {
                if d2(p) > d2(&best) {
                    best = *p;
                }
            }
            let ((x0, z0), (x1, z1)) = ((best.0[0], best.0[2]), (best.1[0], best.1[2]));
            if (x0 - x1) * (x0 - x1) + (z0 - z1) * (z0 - z1) < 1e-6 {
                continue;
            }
            let y0 = {
                let m = if pts[1][1] < pts[0][1] { pts[1][1] } else { pts[0][1] };
                if pts[2][1] < m { pts[2][1] } else { m }
            };
            let r = |v: f64| py_round(v, 3) + 0.0;
            let mut seg = [(r(x0), r(z0)), (r(x1), r(z1))];
            if seg[1].0 < seg[0].0 || (seg[1].0 == seg[0].0 && seg[1].1 < seg[0].1) {
                seg.swap(0, 1);
            }
            let band = (y0 / if wall_height > 0.1 { wall_height } else { 0.1 }).round_ties_even() as i64;
            let key = (seg[0].0.to_bits(), seg[0].1.to_bits(), seg[1].0.to_bits(), seg[1].1.to_bits(), band);
            match index.get(&key) {
                None => {
                    index.insert(key, walls.len());
                    walls.push((key, (y0, [x0, z0], [x1, z1])));
                }
                Some(&i) => {
                    if y0 < walls[i].1 .0 {
                        walls[i].1 = (y0, [x0, z0], [x1, z1]);
                    }
                }
            }
        }
    }
    let quads = walls
        .iter()
        .map(|(_, (y0, p, q))| [[p[0], *y0, p[1]], [p[0], y0 + wall_height, p[1]], [q[0], y0 + wall_height, q[1]], [q[0], *y0, q[1]]])
        .collect();
    Ok((floors, quads))
}

fn to_obj(floors: &[Tri], quads: &[Quad], with_floor: bool) -> String {
    let mut vs: Vec<[f64; 3]> = vec![];
    let mut fs = vec![];
    for q in quads {
        let base = vs.len() + 1;
        vs.extend_from_slice(q);
        fs.push(format!("f {base} {} {} {}", base + 1, base + 2, base + 3));
        fs.push(format!("f {} {} {} {base}", base + 3, base + 2, base + 1));
    }
    if with_floor {
        for t in floors {
            let base = vs.len() + 1;
            vs.extend_from_slice(t);
            fs.push(format!("f {base} {} {}", base + 1, base + 2));
        }
    }
    let mut lines: Vec<String> = vs.iter().map(|p| format!("v {} {} {}", pyrepr::fixed(p[0], 4), pyrepr::fixed(p[1], 4), pyrepr::fixed(p[2], 4))).collect();
    lines.extend(fs);
    lines.join("\n") + "\n"
}

/// `rcb_tool.from_obj` of an OBJ text: replaces old shapes (when `append == false`) or appends
/// new faces alongside existing shapes (when `append == true`, preserving retail shapes & attributes).
pub fn rcb_from_obj_ex(data: &[u8], obj_text: &str, grid: Option<f64>, attribute: u16, append: bool) -> R<Vec<u8>> {
    use crate::level_write::{add_mesh, drop_shape};
    let o = read_obj_text(obj_text, None)?;
    let mut out = data.to_vec();
    if !append {
        let n = rcb_sections(&out)?.len();
        for i in 0..n {
            drop_shape(&mut out, i).map_err(Exit::Err)?;
        }
    }
    let faces: Vec<[i64; 3]> = o.tris.iter().map(|t| [t[0][0], t[1][0], t[2][0]]).collect();
    let u16s = |f: &[i64; 3]| -> R<[u16; 3]> {
        let c = |v: i64| u16::try_from(v).map_err(|_| Exit::Err("ushort format requires 0 <= number <= 65535".into()));
        Ok([c(f[0])?, c(f[1])?, c(f[2])?])
    };
    let grid = grid.filter(|g| *g != 0.0);
    let Some(grid) = grid else {
        let tris: Vec<[u16; 3]> = faces.iter().map(u16s).collect::<R<_>>()?;
        if o.verts.is_empty() {
            return Err(Exit::Err("min() arg is an empty sequence".into()));
        }
        return add_mesh(&out, &o.verts, &tris, 0, attribute).map_err(Exit::Err);
    };
    let mut groups: BTreeMap<(i64, i64), Vec<[i64; 3]>> = BTreeMap::new();
    for f in &faces {
        let cx = py_sum(f.iter().map(|&i| py_index(&o.verts, i).map(|v| v[0]).unwrap_or(f64::NAN))) / 3.0;
        let cz = py_sum(f.iter().map(|&i| py_index(&o.verts, i).map(|v| v[2]).unwrap_or(f64::NAN))) / 3.0;
        for &i in f {
            py_index(&o.verts, i)?;
        }
        groups.entry((py_floordiv(cx, grid) as i64, py_floordiv(cz, grid) as i64)).or_default().push(*f);
    }
    let mut data = out;
    for fs in groups.values() {
        let used: BTreeSet<i64> = fs.iter().flatten().copied().collect();
        let used: Vec<i64> = used.into_iter().collect();
        let remap: HashMap<i64, i64> = used.iter().enumerate().map(|(new, old)| (*old, new as i64)).collect();
        let verts: Vec<[f64; 3]> = used.iter().map(|&i| py_index(&o.verts, i)).collect::<R<_>>()?;
        let tris: Vec<[u16; 3]> = fs.iter().map(|f| u16s(&[remap[&f[0]], remap[&f[1]], remap[&f[2]]])).collect::<R<_>>()?;
        data = add_mesh(&data, &verts, &tris, 0, attribute).map_err(Exit::Err)?;
    }
    Ok(data)
}

/// `rcb_tool.from_obj` of an OBJ text: the old shapes emptied, the faces added as one shape or one per grid cell.
pub fn rcb_from_obj(data: &[u8], obj_text: &str, grid: Option<f64>, attribute: u16) -> R<Vec<u8>> {
    rcb_from_obj_ex(data, obj_text, grid, attribute, false)
}

/// Find the dominant non-zero, non-0xFFFF attribute on upward-facing floor triangles in an RCB
/// so regenerating collision preserves retail/custom floor footsteps and battle-stage attributes.
pub fn dominant_floor_attribute(rcb: &[u8]) -> u16 {
    let Ok(secs) = rcb_sections(rcb) else { return 0 };
    let mut counts: HashMap<u16, usize> = HashMap::new();
    for s in &secs {
        let nv = s.vertices.len();
        for &[i0, i1, i2, attr] in &s.triangles {
            let (i0, i1, i2) = (i0 as usize, i1 as usize, i2 as usize);
            if attr == 0 || attr == 0xFFFF || i0 >= nv || i1 >= nv || i2 >= nv {
                continue;
            }
            let (a, b, c) = (s.vertices[i0], s.vertices[i1], s.vertices[i2]);
            let (ux, uy, uz) = (b[0] - a[0], b[1] - a[1], b[2] - a[2]);
            let (vx, vy, vz) = (c[0] - a[0], c[1] - a[1], c[2] - a[2]);
            let nx = uy * vz - uz * vy;
            let ny = uz * vx - ux * vz;
            let nz = ux * vy - uy * vx;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            if len > 1e-6 && (ny / len).abs() > 0.7 {
                *counts.entry(attr).or_default() += 1;
            }
        }
    }
    counts.into_iter().max_by_key(|(_, c)| *c).map(|(a, _)| a).unwrap_or(0)
}

/// `python -m tools.collision_gen ...`
pub fn cmd_collision_gen(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(
        args,
        &[("--obj", 1), ("--wall-height", 1), ("--floor-max", 1), ("--floor-min", 1), ("--grid", 1), ("--attribute", 1), ("--stage", 1)],
        &["--reset", "--append"],
    )?;
    let level = a.pos.first().cloned().ok_or_else(|| Exit::Usage("the following arguments are required: level".into()))?;
    if a.pos.len() > 1 {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[1..].join(" "))));
    }
    let wall_height = a.float("--wall-height")?.unwrap_or(3.0);
    let (floor_max, floor_min, grid) = (a.float("--floor-max")?, a.float("--floor-min")?, a.float("--grid")?);
    let explicit_attr = a.int("--attribute")?.map(|v| v.clamp(0, 65535) as u16);
    let append = a.flag("--append");
    let bg = crate::level_write::bg_name(root, &level);
    let rel = |p: &Path| pstr(p.strip_prefix(root).unwrap_or(p));
    if a.flag("--reset") {
        let mut gone = vec![];
        for kind in ["chit", "yhit"] {
            let g = generated_path(root, &bg, kind);
            if g.is_file() {
                std::fs::remove_file(&g).map_err(|e| Exit::Err(os_error(&e, &g)))?;
                gone.push(rel(&g));
            }
        }
        let mut r = Py::dict();
        r.set("level", level.as_str()).set("bg", bg.as_str()).set("removed", gone);
        return Ok(json::dumps_compact(&r, true) + "\n");
    }
    let Some(obj) = a.opt("--obj") else { return Err(Exit::Usage("--obj is required".into())) };
    let o = read_obj_text(&read_text_replace(&abs(root, obj))?, None)?;
    let faces: Vec<[i64; 3]> = o.tris.iter().map(|t| [t[0][0], t[1][0], t[2][0]]).collect();
    let (floors, quads) = split_model(&o.verts, &faces, wall_height, floor_max, floor_min)?;
    if !append && floors.is_empty() {
        return Err(Exit::Sys("the model has no up-facing faces in the floor range: nothing to walk on".into()));
    }
    if append && floors.is_empty() && quads.is_empty() {
        return Err(Exit::Sys("the OBJ has no floor or wall faces to append".into()));
    }
    let work = root.join("build").join("collision_gen").join(&bg);
    mkdirs(&work)?;
    let (both_text, walls_text) = (to_obj(&floors, &quads, true), to_obj(&floors, &quads, false));
    write_text(&work.join("walls_floor.obj"), &both_text)?;
    write_text(&work.join("walls.obj"), &walls_text)?;
    let retail = root.join("game_data").join("packs").join("3d").join("bg").join(&bg);
    let mut files = Py::dict();
    let stage_dir = a.opt("--stage");
    let mut used_attr = 0u16;
    for (kind, src) in [("chit", &both_text), ("yhit", &walls_text)] {
        let donor = if append {
            crate::level_write::base_rcb(root, &bg, kind).map_err(Exit::Err)?
        } else {
            read(&retail.join(format!("{bg}_{kind}.rcb")))?
        };
        let src = if kind == "yhit" && quads.is_empty() { &both_text } else { src };
        let attr = if kind == "chit" {
            let a = explicit_attr.unwrap_or_else(|| {
                let existing = crate::level_write::base_rcb(root, &bg, "chit").ok();
                existing.as_deref().map(dominant_floor_attribute).filter(|&x| x != 0).unwrap_or_else(|| dominant_floor_attribute(&donor))
            });
            used_attr = a;
            a
        } else {
            0
        };
        let data = rcb_from_obj_ex(&donor, src, grid, attr, append)?;
        let g = generated_path(root, &bg, kind);
        mkdirs(g.parent().unwrap())?;
        write(&g, &data)?;
        files.set(kind, rel(&g));
        if let Some(s) = stage_dir {
            stage_into(root, &format!("3d/bg/{bg}.pack"), &format!("{bg}_{kind}.rcb"), &data, &abs(root, s), &work.join("staged"))?;
        }
    }
    let mut out = Py::dict();
    out.set("level", level.as_str()).set("bg", bg.as_str()).set("floor_triangles", floors.len()).set("walls", quads.len()).set("attribute", used_attr).set("appended", append).set("files", files);
    if let Some(s) = stage_dir {
        out.set("staged", pstr(&PathBuf::from(s).join("romfs").join("3d").join("bg").join(format!("{bg}.pack"))));
    }
    Ok(json::dumps_compact(&out, true) + "\n")
}

// ---------------------------------------------------------------------------------------------- new_map

fn copy_level_map_row(root: &Path, src: &str, dst: &str, m: &Path, m_text: &Path) -> R<PathBuf> {
    let mut lm = level_map_bytes(root, m)?;
    let row_of = |lm: &[u8], name: &str| -> R<usize> {
        for i in 0..(lm.len().saturating_sub(0x2C)) / 28 {
            let base = 0x2C + i * 28;
            let at = wrap(base, u32at(lm, base)?);
            if at < lm.len() && name24(lm, at) == name {
                return Ok(i);
            }
        }
        Err(Exit::Sys(format!("{name} has no row in syscmn/level_map")))
    };
    let (s, d) = (0x2C + row_of(&lm, src)? * 28, 0x2C + row_of(&lm, dst)? * 28);
    let row = lm[s + 4..s + 28].to_vec();
    lm[d + 4..d + 28].copy_from_slice(&row);
    let work = root.join("build").join("new_map");
    mkdirs(&work)?;
    write(&work.join("level_map.bxon"), &lm)?;
    stage_into(root, "syscmn.pack", "level_map.bxon", &lm, m, &work.join("staged"))?;
    let (rg, mt) = (lm[d + 4], lm[d + 6]);
    update_overrides(root, |ov| {
        let mut e = Py::dict();
        e.set("source", src).set("region", rg).set("map_type", mt);
        ov.set(dst, e);
    })?;
    Ok(m_text.join("romfs").join("syscmn.pack"))
}

/// `python tools/new_map.py SRC DST MOD [--bch model.bch]`: one written path per line.
pub fn cmd_new_map(root: &Path, args: &[String]) -> R<String> {
    let mut args = args.to_vec();
    let mut model = None;
    if let Some(i) = args.iter().position(|a| a == "--bch") {
        model = Some(args.get(i + 1).cloned().ok_or_else(|| Exit::Err("list index out of range".into()))?);
        args.drain(i..(i + 2).min(args.len()));
    }
    if args.len() < 3 {
        return Err(Exit::Err("list index out of range".into()));
    }
    let (src, dst) = (args[0].as_str(), args[1].as_str());
    let m_text = PathBuf::from(&args[2]);
    let m = abs(root, &args[2]);
    let romfs = root.join("game_data").join("romfs");
    let mut out = String::new();
    for (rel, rename) in [(format!("level3d/{src}.pack"), false), (format!("level2d/{src}.pack"), false), (format!("3d/bg/{src}.pack"), true)] {
        let source = romfs.join(&rel);
        if !source.is_file() {
            continue;
        }
        let mut data = read(&source)?;
        if rename {
            data = crate::pack::rename_members(&data, src, dst).map_err(Exit::Err)?;
        }
        let target_rel = rel.replace(src, dst);
        let target = m.join("romfs").join(&target_rel);
        mkdirs(target.parent().unwrap())?;
        write(&target, &data)?;
        if rename
            && let Some(b) = &model {
                let built = crate::pack::rebuild(&data, &format!("{dst}.bch"), &read(&abs(root, b))?).map_err(Exit::Err)?;
                write(&target, &built)?;
            }
        out += &pstr(&m_text.join("romfs").join(&target_rel));
        out.push('\n');
    }
    out += &pstr(&copy_level_map_row(root, src, dst, &m, &m_text)?);
    out.push('\n');
    Ok(out)
}
