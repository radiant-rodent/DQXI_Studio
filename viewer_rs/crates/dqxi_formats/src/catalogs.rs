//! Small catalogues the editor reads: ports of `tools/audio_catalog.py`, `tools/font_tool.py export`
//! (BFFNT glyph sheets, reader from the toolkit's `dq11tool/bffnt.py`) and `tools/build_model_names.py`.

use crate::paths::Shown;
use crate::extract::{mkdirs, write_text};
use crate::json::{dumps_compact, dumps_indent2, dumps_indent2_utf8, Py};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

fn err(e: impl ToString) -> io::Error {
    io::Error::other(e.to_string())
}

/// Sorted like `sorted(Path.glob(...))` on Windows (case-insensitive).
fn sorted_by_name(mut v: Vec<PathBuf>) -> Vec<PathBuf> {
    v.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    v
}

fn files_with_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let v = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|d| d.path())
                .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(ext)))
                .collect()
        })
        .unwrap_or_default();
    sorted_by_name(v)
}

fn count_ext_recursive(dir: &Path, ext: &str) -> usize {
    let mut n = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(ext)) {
                n += 1;
            }
        }
    }
    n
}

fn rel_win(p: &Path, root: &Path) -> String {
    let s = p.strip_prefix(root).unwrap_or(p).to_string_lossy().into_owned();
    if cfg!(windows) { s.replace('/', "\\") } else { s }
}

// ---------------------------------------------------------------------------------------------
// audio catalogue

/// (frames, rate, channels) of a PCM WAV, the way Python's `wave` module reads it.
fn wav_header(data: &[u8]) -> Result<(u64, u32, u16), String> {
    if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err("file does not start with RIFF id".into());
    }
    let mut p = 12;
    let mut fmt: Option<(u16, u32, u16)> = None;
    while p + 8 <= data.len() {
        let id = &data[p..p + 4];
        let size = u32::from_le_bytes(data[p + 4..p + 8].try_into().unwrap()) as usize;
        let body = p + 8;
        if id == b"fmt " {
            if body + 16 > data.len() {
                return Err("fmt chunk too short".into());
            }
            let ch = u16::from_le_bytes([data[body + 2], data[body + 3]]);
            let rate = u32::from_le_bytes(data[body + 4..body + 8].try_into().unwrap());
            let bits = u16::from_le_bytes([data[body + 14], data[body + 15]]);
            fmt = Some((ch, rate, bits));
        } else if id == b"data" {
            let (ch, rate, bits) = fmt.ok_or("data chunk before fmt chunk")?;
            let frame = ch as u64 * bits.div_ceil(8) as u64;
            return Ok((if frame > 0 { size as u64 / frame } else { 0 }, rate, ch));
        }
        p = body + size + (size & 1);
    }
    Err("fmt chunk and/or data chunk missing".into())
}

/// The bytes `wav_header` needs: the RIFF header and every chunk up to the `data` chunk header
/// (the sample data itself is never read).
fn wav_head_bytes(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut out = vec![0u8; 12.min(len as usize)];
    f.read_exact(&mut out)?;
    let mut pos = 12u64;
    while pos + 8 <= len {
        let mut h = [0u8; 8];
        f.seek(SeekFrom::Start(pos))?;
        f.read_exact(&mut h)?;
        out.extend_from_slice(&h);
        let size = u32::from_le_bytes(h[4..8].try_into().unwrap()) as u64;
        if &h[..4] == b"data" {
            break;
        }
        let mut body = vec![0u8; size.min(len - pos - 8) as usize];
        f.read_exact(&mut body)?;
        out.extend_from_slice(&body);
        if size & 1 == 1 {
            out.push(0);
        }
        pos += 8 + size + (size & 1);
    }
    Ok(out)
}

/// `round(x, 2)`
fn round2(x: f64) -> f64 {
    format!("{x:.2}").parse().unwrap()
}

fn track_info(path: &Path, root: &Path) -> Py {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let mut d = Py::dict();
    match wav_head_bytes(path).map_err(|e| e.to_string()).and_then(|b| wav_header(&b)) {
        Ok((frames, rate, ch)) => {
            let dur = if rate > 0 { frames as f64 / rate as f64 } else { 0.0 };
            d.set("name", stem.replace(".dspadpcm", ""))
                .set("path", rel_win(path, root))
                .set("duration", dur)
                .set("seconds", if rate > 0 { round2(dur) } else { 0.0 })
                .set("rate", rate)
                .set("channels", ch)
                .set("frames", frames)
                .set("size", std::fs::metadata(path).map(|m| m.len()).unwrap_or(0));
        }
        Err(e) => {
            d.set("name", stem).set("path", path.to_string_lossy().into_owned()).set("error", e);
        }
    }
    d
}

/// `f"{int(m)}:{s:04.1f}"` of `divmod(seconds, 60)`
fn mmss(seconds: f64) -> String {
    let m = (seconds / 60.0).floor();
    let s = seconds - m * 60.0;
    format!("{}:{:04.1}", m as i64, s)
}

pub fn audio_catalog(root: &Path, log: &dyn Fn(String)) -> io::Result<()> {
    let audio = root.join("game_assets").join("audio");
    let tracks: Vec<Py> = files_with_ext(&audio.join("romfs").join("sound").join("str"), "wav").iter().map(|p| track_info(p, root)).collect();
    let starts = |t: &Py, pre: &str| matches!(t.get("name"), Some(Py::Str(n)) if n.starts_with(pre));
    let bgm: Vec<Py> = tracks.iter().filter(|t| starts(t, "BGM")).cloned().collect();
    let me: Vec<Py> = tracks.iter().filter(|t| starts(t, "ME")).cloned().collect();
    let mut ost = Py::dict();
    ost.set("bgm", Py::List(bgm.clone())).set("jingles", Py::List(me.clone()));
    write_text(&audio.join("ost.json"), &dumps_indent2(&ost))?;
    let mut lines: Vec<String> = [
        "# Dragon Quest XI (3DS) — OST & Audio Catalog",
        "",
        "All tracks are decoded from the retail BCSTM streams to 16-bit PCM WAV.",
        "",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    lines.push(format!("- BGM tracks: **{}**", bgm.len()));
    lines.push(format!("- ME jingles: **{}**", me.len()));
    lines.push(format!("- Total WAV files in the audio tree: **{}**", count_ext_recursive(&audio, "wav")));
    for s in [
        "",
        "Use the **Audio** section of the viewer. The **OST** filter shows the soundtrack; **Jingles**",
        "shows the short ME cues; **Voices/SFX** contains cutscene/voice streams.",
        "",
        "## Music (BGM)",
        "",
        "| Track | Duration | Rate | Channels | File |",
        "|---|---:|---:|---:|---|",
    ] {
        lines.push(s.into());
    }
    let row = |t: &Py| -> String {
        let s = |k: &str| match t.get(k) {
            Some(Py::Str(s)) => s.clone(),
            Some(Py::Int(i)) => i.to_string(),
            _ => String::new(),
        };
        if t.get("error").is_some() {
            format!("| `{}` | error | - | - | `{}` |", s("name"), s("path"))
        } else {
            let dur = match t.get("duration") {
                Some(Py::Float(f)) => *f,
                _ => 0.0,
            };
            format!("| `{}` | {} | {} Hz | {} | `{}` |", s("name"), mmss(dur), s("rate"), s("channels"), s("path"))
        }
    };
    lines.extend(bgm.iter().map(row));
    for s in ["", "## Jingles (ME)", "", "| Track | Duration | Rate | Channels | File |", "|---|---:|---:|---:|---|"] {
        lines.push(s.into());
    }
    lines.extend(me.iter().map(row));
    write_text(&audio.join("AUDIO_CATALOG.md"), &(lines.join("\n") + "\n"))?;
    log(format!("Wrote {}: {} BGM, {} jingles", audio.join("AUDIO_CATALOG.md").shown(), bgm.len(), me.len()));
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// BFFNT fonts

struct Width {
    left: i8,
    glyph: u8,
    chr: u8,
}

struct Font {
    line_feed: u16,
    height: u8,
    width: u8,
    ascent: u8,
    default: Width,
    cmap: BTreeMap<u32, u32>,
    widths: HashMap<u32, Width>,
    // TGLP
    cell_w: u8,
    cell_h: u8,
    sheets: u8,
    sheet_size: u32,
    baseline: u16,
    format: u16,
    cols: u16,
    rows: u16,
    sheet_w: u16,
    sheet_h: u16,
    data_off: u32,
}

fn parse_bffnt(d: &[u8]) -> Result<Font, String> {
    let need = |o: usize, n: usize| if o + n <= d.len() { Ok(()) } else { Err(format!("BFFNT truncated at 0x{o:X}")) };
    let u16_ = |o: usize| -> Result<u16, String> { need(o, 2)?; Ok(u16::from_le_bytes([d[o], d[o + 1]])) };
    let u32_ = |o: usize| -> Result<u32, String> { need(o, 4)?; Ok(u32::from_le_bytes(d[o..o + 4].try_into().unwrap())) };
    let u8_ = |o: usize| -> Result<u8, String> { need(o, 1)?; Ok(d[o]) };
    if d.len() < 4 || !(&d[..4] == b"FFNT" || &d[..4] == b"CFNT") {
        return Err("not a BFFNT".into());
    }
    let p = u16_(6)? as usize;
    need(p, 4)?;
    if &d[p..p + 4] != b"FINF" {
        return Err("no FINF block".into());
    }
    let mut f = Font {
        height: u8_(p + 9)?,
        width: u8_(p + 10)?,
        ascent: u8_(p + 11)?,
        line_feed: u16_(p + 12)?,
        default: Width { left: u8_(p + 0x10)? as i8, glyph: u8_(p + 0x11)?, chr: u8_(p + 0x12)? },
        cmap: BTreeMap::new(),
        widths: HashMap::new(),
        cell_w: 0,
        cell_h: 0,
        sheets: 0,
        sheet_size: 0,
        baseline: 0,
        format: 0,
        cols: 0,
        rows: 0,
        sheet_w: 0,
        sheet_h: 0,
        data_off: 0,
    };
    let (ptr_glyph, ptr_width, ptr_map) = (u32_(p + 0x14)? as usize, u32_(p + 0x18)?, u32_(p + 0x1C)?);
    let tg = ptr_glyph - 8 + 8;
    f.cell_w = u8_(tg)?;
    f.cell_h = u8_(tg + 1)?;
    f.sheets = u8_(tg + 2)?;
    f.sheet_size = u32_(tg + 4)?;
    f.baseline = u16_(tg + 8)?;
    f.format = u16_(tg + 10)?;
    f.cols = u16_(tg + 12)?;
    f.rows = u16_(tg + 14)?;
    f.sheet_w = u16_(tg + 16)?;
    f.sheet_h = u16_(tg + 18)?;
    f.data_off = u32_(tg + 20)?;
    let mut pw = ptr_width as usize;
    while pw != 0 {
        let b = pw - 8;
        let (start, end, nxt) = (u16_(b + 8)? as u32, u16_(b + 10)? as u32, u32_(b + 12)?);
        for gi in start..=end {
            let o = b + 0x10 + (gi - start) as usize * 3;
            f.widths.insert(gi, Width { left: u8_(o)? as i8, glyph: u8_(o + 1)?, chr: u8_(o + 2)? });
        }
        pw = nxt as usize;
    }
    let mut pm = ptr_map as usize;
    while pm != 0 {
        let b = pm - 8;
        let (cs, ce, method, nxt) = (u16_(b + 8)? as u32, u16_(b + 10)? as u32, u16_(b + 12)?, u32_(b + 16)?);
        let body = b + 0x14;
        match method {
            0 => {
                let off = u16_(body)? as u32;
                for c in cs..=ce {
                    f.cmap.insert(c, off + (c - cs));
                }
            }
            1 => {
                for c in cs..=ce {
                    let gi = u16_(body + (c - cs) as usize * 2)?;
                    if gi != 0xFFFF {
                        f.cmap.insert(c, gi as u32);
                    }
                }
            }
            2 => {
                for i in 0..u16_(body)? as usize {
                    f.cmap.insert(u16_(body + 2 + i * 4)? as u32, u16_(body + 4 + i * 4)? as u32);
                }
            }
            _ => {}
        }
        pm = nxt as usize;
    }
    Ok(f)
}

/// The font's kerning table (`KRNG`): pixels added between two characters. The game's text writer applies it
/// to every pair it draws.
pub fn font_kerning(d: &[u8]) -> HashMap<(u16, u16), i16> {
    let mut out = HashMap::new();
    let u16_ = |o: usize| d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let Some(at) = d.windows(4).rposition(|w| w == b"KRNG") else { return out };
    // offsets in the table count 16-bit units from the end of the block's header
    let base = at + 8;
    for i in 0..u16_(base).unwrap_or(0) as usize {
        let (Some(first), Some(off)) = (u16_(base + 2 + 4 * i), u16_(base + 4 + 4 * i)) else { break };
        let row = base + 2 * off as usize;
        for k in 0..u16_(row).unwrap_or(0) as usize {
            let (Some(second), Some(v)) = (u16_(row + 2 + 4 * k), u16_(row + 4 + 4 * k)) else { break };
            out.insert((first, second), v as i16);
        }
    }
    out
}

pub(crate) fn export_font(path: &Path, out_dir: &Path) -> Result<Py, String> {
    use crate::pica_tex::{decode_tiled, Fmt};
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let f = parse_bffnt(&data)?;
    let fmt = Fmt::from_pica(f.format as u32).ok_or_else(|| format!("KeyError: {}", f.format))?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    mkdirs(out_dir).map_err(|e| e.to_string())?;
    for i in 0..f.sheets as usize {
        let start = f.data_off as usize + i * f.sheet_size as usize;
        let end = (start + f.sheet_size as usize).min(data.len());
        let mut rgba = decode_tiled(&data[start.min(end)..end], f.sheet_w as usize, f.sheet_h as usize, fmt)?;
        if matches!(fmt, Fmt::A4 | Fmt::A8) {
            for px in rgba.chunks_exact_mut(4) {
                px[..3].fill(255);
            }
        }
        crate::png_out::write_rgba(&out_dir.join(format!("{stem}_sheet{i}.png")), f.sheet_w as u32, f.sheet_h as u32, &rgba, &[])?;
    }
    let mut glyphs = Py::dict();
    for (cp, gi) in &f.cmap {
        let w = f.widths.get(gi).unwrap_or(&f.default);
        glyphs.set(&cp.to_string(), Py::List(vec![(*gi).into(), (w.left as i64).into(), w.glyph.into(), w.chr.into()]));
    }
    let d = &f.default;
    let mut meta = Py::dict();
    meta.set("name", stem.as_str())
        .set("format", fmt.name())
        .set("cell_w", f.cell_w)
        .set("cell_h", f.cell_h)
        .set("baseline", f.baseline)
        .set("cols", f.cols)
        .set("rows", f.rows)
        .set("sheet_w", f.sheet_w)
        .set("sheet_h", f.sheet_h)
        .set("sheets", f.sheets)
        .set("line_feed", f.line_feed)
        .set("ascent", f.ascent)
        .set("height", f.height)
        .set("width", f.width)
        .set("default", Py::List(vec![(d.left as i64).into(), d.glyph.into(), d.chr.into()]))
        .set("glyphs", glyphs);
    std::fs::write(out_dir.join(format!("{stem}.font.json")), dumps_compact(&meta, false)).map_err(|e| e.to_string())?;
    Ok(meta)
}

/// `font_tool.py export [--font STEM] [--out DIR]`; returns the number of fonts written.
pub fn export_fonts(root: &Path, font: Option<&str>, out: Option<&Path>, log: &dyn Fn(String)) -> io::Result<usize> {
    let src = root.join("game_data").join("romfs").join("font");
    let out = out.map(Path::to_path_buf).unwrap_or_else(|| root.join("game_assets").join("fonts"));
    let mut paths = files_with_ext(&src, "bffnt");
    if let Some(f) = font {
        paths.retain(|p| p.file_stem().unwrap_or_default().to_string_lossy().eq_ignore_ascii_case(f));
    }
    if paths.is_empty() {
        return Err(err(format!("no fonts found in {}", src.shown())));
    }
    for p in &paths {
        let m = export_font(p, &out).map_err(err)?;
        let g = |k: &str| match m.get(k) {
            Some(Py::Int(i)) => i.to_string(),
            Some(Py::Str(s)) => s.clone(),
            Some(Py::Dict(d)) => d.len().to_string(),
            _ => String::new(),
        };
        log(format!("{}: {} glyphs, {} sheet(s) {}x{} {}", g("name"), g("glyphs"), g("sheets"), g("sheet_w"), g("sheet_h"), g("format")));
    }
    Ok(paths.len())
}

// ---------------------------------------------------------------------------------------------
// model and area names

fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

fn clean_name(text: &str) -> String {
    let t = text.replace("{noun}", "").replace(['\n', '\r'], " ");
    t.split(is_py_space).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

/// `re.sub("\x01(.*?)\x02.*?\x03", r"\1", text, flags=re.S)`
pub(crate) fn plain_jp(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    loop {
        let Some(a) = rest.find('\x01') else { break };
        let after = &rest[a + 1..];
        let m = after.find('\x02').and_then(|b| after[b + 1..].find('\x03').map(|c| (b, b + 1 + c)));
        match m {
            Some((b, c)) => {
                out.push_str(&rest[..a]);
                out.push_str(&after[..b]);
                rest = &after[c + 1..];
            }
            None => {
                // no match starting here: later \x01 cannot match either (they need the same \x02 / \x03)
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn preview_string(cell: Option<&Value>) -> String {
    let Some(Value::String(h)) = cell.and_then(|c| c.get("$preview")) else { return String::new() };
    if h.is_empty() || h.len() % 2 == 1 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return String::new();
    }
    let bytes: Vec<u8> = (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect();
    let head = bytes.split(|b| *b == 0).next().unwrap_or(&[]);
    let s: String = head.iter().filter(|b| b.is_ascii()).map(|b| *b as char).collect();
    s.trim_matches('@').to_string()
}

fn load(p: &Path) -> io::Result<Value> {
    serde_json::from_slice(&std::fs::read(p)?).map_err(err)
}

fn root_list(v: &Value) -> &[Value] {
    v.get("root").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn str_at<'a>(e: &'a Value, key: &str, sub: &str) -> &'a str {
    e.get(key).and_then(|c| c.get(sub)).and_then(Value::as_str).unwrap_or("")
}

struct Db(Option<rusqlite::Connection>);

impl Db {
    fn open(root: &Path) -> Db {
        let p = crate::paths::translate(root).join("workspace").join("project.db");
        if !p.is_file() {
            return Db(None);
        }
        Db(rusqlite::Connection::open_with_flags(&p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI).ok())
    }
    /// plain -> cleaned translation (first wins) for one bank
    fn plain_map(&self, entry: &str) -> Result<HashMap<String, String>, String> {
        let mut out = HashMap::new();
        let Some(c) = &self.0 else { return Ok(out) };
        let mut st = c
            .prepare("select s.plain, s.translation from entry e join source s on s.id=e.source_id where e.entry=?1 and s.translation is not null")
            .map_err(|e| e.to_string())?;
        let rows = st.query_map([entry], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
        for r in rows {
            let (plain, tr) = r.map_err(|e| e.to_string())?;
            out.entry(plain).or_insert_with(|| clean_name(&tr));
        }
        Ok(out)
    }
    fn seq_map(&self, entry: &str) -> Result<BTreeMap<i64, String>, String> {
        let mut out = BTreeMap::new();
        let Some(c) = &self.0 else { return Ok(out) };
        let mut st = c
            .prepare("select e.seq, s.translation from entry e join source s on s.id=e.source_id where e.entry=?1 and s.translation is not null order by e.seq")
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([entry], |r| {
                let seq = match r.get_ref(0)? {
                    rusqlite::types::ValueRef::Integer(i) => i,
                    rusqlite::types::ValueRef::Real(f) => f as i64,
                    rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).trim().parse().unwrap_or(0),
                    _ => 0,
                };
                Ok((seq, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            let (seq, tr) = r.map_err(|e| e.to_string())?;
            out.insert(seq, clean_name(&tr));
        }
        Ok(out)
    }
}

/// `build_model_names.py`: `game_assets/models/model_names.json` and `game_assets/maps/area_names.json`.
pub fn build_model_names(root: &Path, log: &dyn Fn(String)) -> io::Result<()> {
    let tables = root.join("game_assets").join("tables").join("packs");
    let models = root.join("game_assets").join("models").join("packs").join("3d").join("model");
    let db = Db::open(root);
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    names.insert("cha01000a".into(), "The Luminary".into());

    // monsters
    let enemy = load(&tables.join("gamecmn").join("enemy_base.json"))?;
    let tr = db.seq_map("enemy_base.bxon").map_err(err)?;
    let base_seq = tr.keys().next().copied().unwrap_or(0);
    let mut enemies = 0;
    for (i, e) in root_list(&enemy).iter().enumerate() {
        let code = preview_string(e.get("+0x10")).to_lowercase();
        if let Some(name) = tr.get(&(base_seq + i as i64))
            && !code.is_empty() && !name.is_empty() && !names.contains_key(&code) {
                names.insert(code, name.clone());
                enemies += 1;
            }
    }

    // item models
    let mut items = 0;
    let (item_p, res_p) = (tables.join("syscmn").join("item.json"), tables.join("gamecmn").join("res_model3d.json"));
    if item_p.is_file() && res_p.is_file() {
        let codes: Vec<String> = root_list(&load(&res_p)?).iter().map(|e| preview_string(e.get("+0x00")).to_lowercase()).collect();
        let english = db.plain_map("item.bxon").map_err(err)?;
        let exported: HashSet<String> = std::fs::read_dir(&models)
            .map(|rd| rd.flatten().map(|d| d.file_name().to_string_lossy().to_lowercase()).collect())
            .unwrap_or_default();
        for e in root_list(&load(&item_p)?) {
            let jp = plain_jp(str_at(e, "+0x00", "$string"));
            let name = english.get(&jp).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| clean_name(&jp));
            let m = e.get("+0x24").and_then(|c| c.get("u32"));
            let Some(m) = m.filter(|v| !v.is_null()) else { continue };
            let m = m.as_u64().unwrap_or(0);
            if name.is_empty() || m == 0xFFFFFFFF {
                continue;
            }
            let v = e.get("+0x28").and_then(|c| c.get("u32")).and_then(Value::as_u64).unwrap_or(0) & 0xFF;
            let variant = char::from_u32('a' as u32 + v as u32).unwrap();
            for row in [m & 0xFFFF, m >> 16] {
                let Some(code) = codes.get(row as usize).filter(|c| !c.is_empty()) else { continue };
                let with = format!("{code}{variant}");
                let key = if exported.contains(&with) { with } else { code.clone() };
                if let std::collections::btree_map::Entry::Vacant(e) = names.entry(key) {
                    e.insert(name.clone());
                    items += 1;
                }
            }
        }
    }

    // detail suffixes (_h / _l) inherit the base name
    for d in std::fs::read_dir(&models).into_iter().flatten().flatten() {
        let stem = d.file_name().to_string_lossy().to_lowercase();
        let base = stem.strip_suffix("_h").or_else(|| stem.strip_suffix("_l")).map(str::to_string);
        if let Some(base) = base
            && let Some(n) = names.get(&base).cloned() {
                names.entry(stem).or_insert(n);
            }
    }
    let out = root.join("game_assets").join("models").join("model_names.json");
    mkdirs(out.parent().unwrap())?;
    let mut obj = Py::dict();
    for (k, v) in &names {
        obj.set(k, v.as_str());
    }
    write_text(&out, &dumps_indent2_utf8(&obj))?;
    log(format!("wrote {}: {} names ({enemies} monsters, {items} item models)", out.shown(), names.len()));

    // areas
    let mut areas: BTreeMap<String, String> = BTreeMap::new();
    let la = tables.join("syscmn").join("level_area.json");
    if la.is_file() {
        let english = db.plain_map("level_area.bxon").map_err(err)?;
        for e in root_list(&load(&la)?) {
            let code = preview_string(e.get("+0x10")).to_lowercase();
            let jp = plain_jp(str_at(e, "+0x0C", "$string"));
            let name = english.get(&jp).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| clean_name(&jp));
            if !code.is_empty() && !name.is_empty() {
                areas.entry(code).or_insert(name);
            }
        }
    }
    let area_out = root.join("game_assets").join("maps").join("area_names.json");
    mkdirs(area_out.parent().unwrap())?;
    let mut obj = Py::dict();
    for (k, v) in &areas {
        obj.set(k, v.as_str());
    }
    write_text(&area_out, &dumps_indent2_utf8(&obj))?;
    log(format!("wrote {}: {} area names", area_out.shown(), areas.len()));
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn ruby_and_names() {
        assert_eq!(super::plain_jp("a\x01漢字\x02かんじ\x03b\x01x"), "a漢字b\x01x");
        assert_eq!(super::clean_name(" a{noun}\n b\u{3000}c "), "a b c");
    }
}
