//! `dqxi convert`: the Rust version of `tools/convert_assets.py`. Families are added one by one
//! as each is parity-proven (docs/agents/RUST_PORT_PLAN.md, RP1a-f).

use crate::paths::Shown;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use rayon::prelude::*;
use serde::Serialize;
use serde_json::Value;

use crate::extract::{mkdirs, write_text};
use crate::json::{dumps_compact, dumps_indent2, OrderedMap};
use crate::paths::rel_str;

pub const FAMILIES: [&str; 6] = ["textures", "layouts", "scripts", "tables", "audio", "models"];

/// Files under `dir` (recursive) whose extension matches `ext` case-insensitively (Windows glob).
pub fn rglob(dir: &Path, ext: &str) -> Vec<PathBuf> {
    fn walk(d: &Path, ext: &str, out: &mut Vec<PathBuf>) {
        let Ok(rd) = fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&p, ext, out),
                Ok(_) if p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) => out.push(p),
                _ => {}
            }
        }
    }
    fn walk_par(d: &Path, ext: &str, depth: usize) -> Vec<PathBuf> {
        let Ok(rd) = fs::read_dir(d) else { return Vec::new() };
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(p),
                Ok(_) if p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) => files.push(p),
                _ => {}
            }
        }
        if depth < 2 && dirs.len() > 1 {
            let sub: Vec<Vec<PathBuf>> = dirs.par_iter().map(|p| walk_par(p, ext, depth + 1)).collect();
            for s in sub {
                files.extend(s);
            }
        } else {
            for p in dirs {
                walk(&p, ext, &mut files);
            }
        }
        files
    }
    let mut out = walk_par(dir, ext, 0);
    out.par_sort_by_key(|p| p.to_string_lossy().to_lowercase());
    out
}

/// Like `rglob`, but captures each file's byte length from `DirEntry::metadata()` (on Windows,
/// `FindNextFileW` already provides the size with zero extra syscalls).
fn rglob_with_size(dir: &Path, ext: &str) -> Vec<(PathBuf, u64)> {
    fn walk(d: &Path, ext: &str, out: &mut Vec<(PathBuf, u64)>) {
        let Ok(rd) = fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&p, ext, out),
                Ok(_) if p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) => {
                    let len = e.metadata().map(|m| m.len()).unwrap_or(0);
                    out.push((p, len));
                }
                _ => {}
            }
        }
    }
    fn walk_par(d: &Path, ext: &str, depth: usize) -> Vec<(PathBuf, u64)> {
        let Ok(rd) = fs::read_dir(d) else { return Vec::new() };
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(p),
                Ok(_) if p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) => {
                    let len = e.metadata().map(|m| m.len()).unwrap_or(0);
                    files.push((p, len));
                }
                _ => {}
            }
        }
        if depth < 2 && dirs.len() > 1 {
            let sub: Vec<Vec<(PathBuf, u64)>> = dirs.par_iter().map(|p| walk_par(p, ext, depth + 1)).collect();
            for s in sub {
                files.extend(s);
            }
        } else {
            for p in dirs {
                walk(&p, ext, &mut files);
            }
        }
        files
    }
    walk_par(dir, ext, 0)
}

/// `path.with_suffix(new)` on the last component.
pub fn with_suffix(p: &Path, new: &str) -> PathBuf {
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    p.with_file_name(format!("{stem}{new}"))
}

/// One manifest row; keys keep Python's dict order.
pub type Row = OrderedMap<Value>;

#[derive(Serialize)]
pub struct ErrorRow {
    pub source: String,
    pub error: String,
}

#[derive(Serialize)]
struct Summary<'a> {
    files: usize,
    errors: &'a [ErrorRow],
    error_count: usize,
    by_extension: OrderedMap<u64>,
}

/// `<name>_manifest.jsonl` (compact, UTF-8) + `<name>_summary.json`, as `write_manifest` does.
pub fn write_manifest(assets: &Path, name: &str, rows: &[Row], errors: &[ErrorRow]) -> io::Result<()> {
    mkdirs(assets)?;
    let mut jsonl = String::new();
    for r in rows {
        jsonl.push_str(&dumps_compact(r, false));
        jsonl.push('\n');
    }
    write_text(&assets.join(format!("{name}_manifest.jsonl")), &jsonl)?;
    let mut ext: OrderedMap<u64> = OrderedMap::default();
    for r in rows {
        let e = match r.get("output_ext").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            Some(e) => e.to_string(),
            None => {
                let out = r.get("output").and_then(|v| v.as_str()).unwrap_or("");
                match out.rsplit_once('.') {
                    Some((_, e)) => e.to_lowercase(),
                    None => "<none>".into(),
                }
            }
        };
        ext.add(&e, 1);
    }
    ext.sort_by_count_desc();
    let summary = Summary { files: rows.len(), errors: &errors[..errors.len().min(200)], error_count: errors.len(), by_extension: ext };
    write_text(&assets.join(format!("{name}_summary.json")), &dumps_indent2(&summary))
}

/// Runs `work` over `srcs` in parallel; rows sorted by `source`, errors in completion-independent
/// (source) order.
fn run_family(
    label: &str,
    srcs: &[PathBuf],
    every: usize,
    log: &(dyn Fn(String) + Sync),
    work: impl Fn(&Path) -> Result<Row, String> + Sync,
    data_dir: &Path,
) -> (Vec<Row>, Vec<ErrorRow>) {
    let started = Instant::now();
    let done = AtomicUsize::new(0);
    let total = srcs.len();
    let results: Vec<Result<Row, ErrorRow>> = srcs
        .par_iter()
        .map(|s| {
            let r = work(s).map_err(|error| ErrorRow { source: rel_str(s, data_dir), error });
            let i = done.fetch_add(1, Ordering::Relaxed) + 1;
            if i % every == 0 || i == total {
                log(format!("  {i}/{total} {label} ({:.0}/s)", i as f64 / started.elapsed().as_secs_f64().max(1e-6)));
            }
            r
        })
        .collect();
    let mut rows = Vec::new();
    let mut errors = Vec::new();
    for r in results {
        match r {
            Ok(v) => rows.push(v),
            Err(e) => errors.push(e),
        }
    }
    rows.sort_by(|a, b| a.get("source").and_then(|v| v.as_str()).cmp(&b.get("source").and_then(|v| v.as_str())));
    (rows, errors)
}

fn thousands(n: usize) -> String {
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

pub fn convert_textures(root: &Path, log: &(dyn Fn(String) + Sync)) -> (Vec<Row>, Vec<ErrorRow>) {
    let data = root.join("game_data");
    let assets = root.join("game_assets");
    let out_root = assets.join("textures");
    let srcs = rglob(&data.join("arcs"), "bflim");
    log(format!("Converting {} BFLIM textures...", thousands(srcs.len())));
    let (rows, errors) = run_family("textures", &srcs, 250, log, |src| {
        let rel = src.strip_prefix(&data).unwrap_or(src);
        let out = with_suffix(&out_root.join(rel), ".png");
        let bytes = fs::read(src).map_err(|e| e.to_string())?;
        let info = crate::bflim::to_png(&bytes, &out)?;
        let mut row = Row::default();
        row.push("source", rel.to_string_lossy().into_owned().into());
        row.push("output", rel_str(&out, root).into());
        let v = serde_json::to_value(&info).map_err(|e| e.to_string())?;
        // python: {"source", "output", **info} with info keys in bflim_info order
        for k in ["width", "height", "alignment", "format", "flags", "format_name", "size"] {
            row.push(k, v[k].clone());
        }
        Ok(row)
    }, &data);
    let _ = write_manifest(&assets, "textures", &rows, &errors);
    (rows, errors)
}

pub fn convert_layouts(root: &Path, log: &(dyn Fn(String) + Sync)) -> (Vec<Row>, Vec<ErrorRow>) {
    let data = root.join("game_data");
    let assets = root.join("game_assets");
    let out_root = assets.join("layouts");
    let mut srcs = rglob(&data.join("arcs"), "bflyt");
    srcs.extend(rglob(&data.join("arcs"), "bflan"));
    log(format!("Converting {} BFLYT/BFLAN files...", thousands(srcs.len())));
    let (rows, errors) = run_family("layouts", &srcs, 250, log, |src| {
        let rel = src.strip_prefix(&data).unwrap_or(src);
        let ext = rel.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let out = with_suffix(&out_root.join(rel), &format!(".{ext}.json"));
        if let Some(p) = out.parent() {
            mkdirs(p).map_err(|e| e.to_string())?;
        }
        let bytes = fs::read(src).map_err(|e| e.to_string())?;
        let doc = if ext.eq_ignore_ascii_case("bflyt") { crate::layout::parse_bflyt(&bytes)? } else { crate::layout::parse_bflan(&bytes)? };
        write_text(&out, &crate::json::dumps_indent2_utf8(&doc)).map_err(|e| e.to_string())?;
        let mut row = Row::default();
        row.push("source", rel.to_string_lossy().into_owned().into());
        row.push("output", rel_str(&out, root).into());
        row.push("format", match doc.get("format") {
            Some(crate::json::Py::Str(s)) => Value::from(s.clone()),
            _ => Value::Null,
        });
        Ok(row)
    }, &data);
    let _ = write_manifest(&assets, "layouts", &rows, &errors);
    (rows, errors)
}

pub fn convert_tables(root: &Path, log: &(dyn Fn(String) + Sync)) -> (Vec<Row>, Vec<ErrorRow>) {
    let data = root.join("game_data");
    let assets = root.join("game_assets");
    let out_root = assets.join("tables");
    let srcs = rglob(&data.join("packs"), "bxon");
    log(format!("Decoding {} BXON tables...", thousands(srcs.len())));
    let (rows, errors) = run_family("tables", &srcs, 250, log, |src| {
        let rel = src.strip_prefix(&data).unwrap_or(src);
        let out = with_suffix(&out_root.join(rel), ".json");
        if let Some(p) = out.parent() {
            mkdirs(p).map_err(|e| e.to_string())?;
        }
        let raw = fs::read(src).map_err(|e| e.to_string())?;
        let table = crate::bxon::Bxon::parse(&raw)?;
        let (payload, mode) = if ["Level3DBin", "Level2DBin", "LevelDMapBin"].contains(&table.type_name.as_str()) {
            (crate::json::dumps_indent2_utf8(&table.to_py()), "string-index")
        } else {
            (crate::json::dumps_indent2_utf8(&crate::bxon::StructDecoder::new(&raw)?.decode()?), "structural")
        };
        write_text(&out, &payload).map_err(|e| e.to_string())?;
        let mut row = Row::default();
        row.push("source", rel.to_string_lossy().into_owned().into());
        row.push("output", rel_str(&out, root).into());
        row.push("type", table.type_name.clone().into());
        row.push("strings", table.strings.len().into());
        row.push("mode", mode.into());
        Ok(row)
    }, &data);
    let _ = write_manifest(&assets, "tables", &rows, &errors);
    (rows, errors)
}

pub fn convert_audio(root: &Path, log: &(dyn Fn(String) + Sync)) -> (Vec<Row>, Vec<ErrorRow>) {
    let data = root.join("game_data");
    let assets = root.join("game_assets");
    let out_root = assets.join("audio");
    let srcs = rglob(&data.join("romfs"), "bcstm");
    log(format!("Decoding {} BCSTM streams to WAV...", thousands(srcs.len())));
    let (rows, mut errors) = run_family("streams", &srcs, 250, log, |src| {
        let rel = src.strip_prefix(&data).unwrap_or(src);
        let out = with_suffix(&out_root.join(rel), ".wav");
        let bytes = fs::read(src).map_err(|e| e.to_string())?;
        let size = crate::audio::bcstm_to_wav(&bytes, &out)?;
        let mut row = Row::default();
        row.push("source", rel.to_string_lossy().into_owned().into());
        row.push("output", rel_str(&out, root).into());
        row.push("bytes", size.into());
        Ok(row)
    }, &data);
    let _ = write_manifest(&assets, "audio", &rows, &errors);
    // python unpacks the sound archives after writing the manifest; their errors only reach the count
    for bcsar in rglob(&data.join("romfs").join("sound"), "bcsar") {
        let stem = bcsar.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let r = fs::read(&bcsar).map_err(|e| e.to_string()).and_then(|b| crate::audio::unpack_bcsar(&b, &out_root.join("archives").join(stem)));
        if let Err(error) = r {
            errors.push(ErrorRow { source: rel_str(&bcsar, &data), error });
        }
    }
    (rows, errors)
}

pub fn convert_scripts(root: &Path, log: &(dyn Fn(String) + Sync)) -> (Vec<Row>, Vec<ErrorRow>) {
    let data = root.join("game_data");
    let assets = root.join("game_assets");
    let out_root = assets.join("scripts");
    let srcs = rglob(&data.join("packs"), "cnut");
    log(format!("Disassembling {} CNUT scripts...", thousands(srcs.len())));
    let (rows, errors) = run_family("scripts", &srcs, 100, log, |src| {
        let rel = src.strip_prefix(&data).unwrap_or(src);
        let out = with_suffix(&out_root.join(rel), ".nut");
        if let Some(p) = out.parent() {
            mkdirs(p).map_err(|e| e.to_string())?;
        }
        let bytes = fs::read(src).map_err(|e| e.to_string())?;
        let func = crate::cnut::parse(&bytes)?;
        let text = crate::cnut::disasm(&func, "")?;
        write_text(&out, &text).map_err(|e| e.to_string())?;
        let roundtrip = crate::cnut::build(&func) == bytes;
        let mut row = Row::default();
        row.push("source", rel.to_string_lossy().into_owned().into());
        row.push("output", rel_str(&out, root).into());
        row.push("roundtrip", roundtrip.into());
        Ok(row)
    }, &data);
    let _ = write_manifest(&assets, "scripts", &rows, &errors);
    (rows, errors)
}

#[derive(Serialize)]
struct FamilyCount {
    outputs: usize,
    errors: usize,
}
/// BCH -> OBJ + glTF (+ textures, baked face composites), port of `convert_models` / `_convert_model`.
pub fn convert_models(root: &Path, log: &(dyn Fn(String) + Sync)) -> (Vec<Row>, Vec<ErrorRow>) {
    let data = root.join("game_data");
    let assets = root.join("game_assets");
    let ((mut srcs, romfs_srcs), maps_res) = rayon::join(
        || rayon::join(|| rglob_with_size(&data.join("packs"), "bch"), || rglob_with_size(&data.join("romfs"), "bch")),
        || crate::bch::Maps::load(&assets.join("models")),
    );
    srcs.extend(romfs_srcs);
    // developer filter: DQXI_ONLY=<substring> converts only matching files (quick checks)
    if let Some(only) = std::env::var_os("DQXI_ONLY") {
        let only = only.to_string_lossy().to_lowercase();
        srcs.retain(|(s, _)| only.split(',').any(|o| s.to_string_lossy().to_lowercase().contains(o)));
    }
    log(format!("Converting {} BCH model files...", thousands(srcs.len())));
    let maps = match maps_res {
        Ok(m) => m,
        Err(e) => return (vec![], vec![ErrorRow { source: "game_assets/models".into(), error: e }]),
    };
    // biggest files first so no worker is left with a long tail
    srcs.par_sort_unstable_by_key(|(_, len)| std::cmp::Reverse(*len));
    let srcs: Vec<PathBuf> = srcs.into_iter().map(|(s, _)| s).collect();
    let started = Instant::now();
    let done = AtomicUsize::new(0);
    let total = srcs.len();
    let results: Vec<Result<Option<Row>, ErrorRow>> = srcs
        .par_iter()
        .map(|src| {
            let r = convert_model(root, &data, &assets, src, &maps).map_err(|error| ErrorRow { source: rel_str(src, &data), error });
            let i = done.fetch_add(1, Ordering::Relaxed) + 1;
            if i % 250 == 0 || i == total {
                log(format!("  {i}/{total} BCH ({:.0}/s)", i as f64 / started.elapsed().as_secs_f64().max(1e-6)));
            }
            r
        })
        .collect();
    let mut rows = Vec::new();
    let mut errors = Vec::new();
    for r in results {
        match r {
            Ok(Some(row)) => rows.push(row),
            Ok(None) => {}
            Err(e) if errors.len() < 500 => errors.push(e),
            Err(_) => {}
        }
    }
    rows.sort_by(|a: &Row, b: &Row| a.get("source").and_then(|v| v.as_str()).cmp(&b.get("source").and_then(|v| v.as_str())));
    let _ = write_manifest(&assets, "models", &rows, &errors);
    if std::env::var_os("DQXI_ONLY").is_none() && !rows.is_empty() {
        let _ = fs::write(models_rev_file(&assets.join("models")), MODELS_REV);
    }
    if std::env::var_os("DQXI_PROFILE").is_some() {
        log(format!("  profile: parse {:.1}s, write {:.1}s (thread time)", PROF_PARSE.load(Ordering::Relaxed) as f64 / 1e6, PROF_WRITE.load(Ordering::Relaxed) as f64 / 1e6));
    }
    (rows, errors)
}

/// Goes up when models come out differently than before, so that `refresh_models` repairs existing projects.
const MODELS_REV: &str = "3";

fn models_rev_file(models: &Path) -> PathBuf {
    models.join("export_rev.txt")
}

/// Brings models exported by an older version up to date: reads the material data again and exports the models that
/// come out differently. Returns how many. Whatever stops it halfway, the next start begins again.
pub fn refresh_models(root: &Path) -> Result<usize, String> {
    let (data, assets) = (root.join("game_data"), root.join("game_assets"));
    let models = assets.join("models");
    let rev = fs::read_to_string(models_rev_file(&models)).ok().and_then(|t| t.trim().parse::<u32>().ok()).unwrap_or(1);
    if rev.to_string() == MODELS_REV || !models.join("material_map.json.gz").is_file() || !models.join("packs").is_dir() {
        return Ok(0);
    }
    let fresh = models.join("maps_new");
    let old_maps = rev < 2;
    if old_maps {
        crate::h3d::write_maps(root, &fresh, &|_| {}).map_err(|e| e.to_string())?;
    }
    let maps = crate::bch::Maps::load(if old_maps { &fresh } else { &models })?;
    let mut changed: Vec<PathBuf> = vec![];
    if old_maps {
        let differs = |(key, entries): &(&String, &serde_json::Value)| entries.as_array().is_some_and(|e| e.iter().any(|e| crate::bch::changed_in_rev_2(key, e)));
        changed.extend(maps.material.iter().filter(differs).map(|(key, _)| root.join(key)));
    }
    // rev 3: parts stored around their own centre
    let mut files = rglob_with_size(&data.join("packs"), "bch");
    files.extend(rglob_with_size(&data.join("romfs"), "bch"));
    let moved = |src: &PathBuf| fs::read(src).is_ok_and(|b| crate::bch::BchParser::new(&b, None).is_ok_and(|p| p.has_position_offsets()));
    changed.extend(files.into_par_iter().map(|(src, _)| src).filter(moved).collect::<Vec<_>>());
    changed.sort();
    changed.dedup();
    let failed: Vec<String> = changed.par_iter().filter_map(|src| convert_model(root, &data, &assets, src, &maps).err().map(|e| format!("{}: {e}", src.shown()))).collect();
    if let Some(first) = failed.first() {
        return Err(format!("{} of {} models failed, first {first}", failed.len(), changed.len()));
    }
    if old_maps {
        for name in ["material_map.json.gz", "skin_map.json.gz"] {
            fs::rename(fresh.join(name), models.join(name)).map_err(|e| e.to_string())?;
        }
        let _ = fs::remove_dir(&fresh);
    }
    fs::write(models_rev_file(&models), MODELS_REV).map_err(|e| e.to_string())?;
    Ok(changed.len())
}

pub static PROF_PARSE: AtomicU64 = AtomicU64::new(0);
pub static PROF_WRITE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn convert_model(root: &Path, data: &Path, assets: &Path, src: &Path, maps: &crate::bch::Maps) -> Result<Option<Row>, String> {
    let rel = src.strip_prefix(data).unwrap_or(src);
    let stem = src.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let target = assets.join("models").join(rel.parent().unwrap_or(Path::new(""))).join(&stem);
    let bytes = fs::read(src).map_err(|e| e.to_string())?;
    let key = src.strip_prefix(root).ok().map(|p| p.to_string_lossy().replace('\\', "/"));
    let t0 = Instant::now();
    let parser = crate::bch::BchParser::new(&bytes, key)?;
    let Some(model) = parser.parse_model(&stem, maps)? else { return Ok(None) };
    if model.meshes.is_empty() {
        return Ok(None);
    }
    let t1 = Instant::now();
    crate::model_export::write_model(&model, &target, &stem)?;
    PROF_PARSE.fetch_add((t1 - t0).as_micros() as u64, Ordering::Relaxed);
    if std::env::var_os("DQXI_PROFILE").is_some() && (t1 - t0).as_secs_f64() > 1.0 {
        eprintln!("  slow parse {:.1}s {}", (t1 - t0).as_secs_f64(), rel.shown());
    }
    PROF_WRITE.fetch_add(t1.elapsed().as_micros() as u64, Ordering::Relaxed);
    let mut row = Row::default();
    row.push("source", rel.to_string_lossy().into_owned().into());
    row.push("output", rel_str(&target, root).into());
    row.push("output_ext", "gltf".into());
    row.push("models", 1.into());
    row.push("meshes", model.meshes.len().into());
    row.push("vertices", model.meshes.iter().map(|m| m.positions.len()).sum::<usize>().into());
    row.push("triangles", model.meshes.iter().map(|m| m.indices.len() / 3).sum::<usize>().into());
    Ok(Some(row))
}

#[derive(Serialize)]
struct RunInfo {
    generated_at: String,
    elapsed_seconds: f64,
    families: OrderedMap<FamilyCount>,
}

/// `dqxi convert [--textures ...|--all]`. Families not ported yet are reported and skipped.
pub fn convert(root: &Path, selected: &[String], log: &(dyn Fn(String) + Sync)) -> io::Result<Vec<String>> {
    let assets = root.join("game_assets");
    mkdirs(&assets)?;
    let started = Instant::now();
    let mut fams = OrderedMap::default();
    let mut skipped = Vec::new();
    for name in selected {
        let (rows, errors) = match name.as_str() {
            "textures" => convert_textures(root, log),
            "layouts" => convert_layouts(root, log),
            "tables" => convert_tables(root, log),
            "audio" => convert_audio(root, log),
            "scripts" => convert_scripts(root, log),
            "models" => convert_models(root, log),
            other => {
                log(format!("  -> {other}: not ported to Rust yet (run tools/convert_assets.py --{other})\n"));
                skipped.push(other.to_string());
                continue;
            }
        };
        log(format!("  -> {name}: {} outputs, {} errors\n", thousands(rows.len()), errors.len()));
        fams.push(name, FamilyCount { outputs: rows.len(), errors: errors.len() });
    }
    let elapsed = (started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let info = RunInfo { generated_at: crate::extract::utc_now(), elapsed_seconds: elapsed, families: fams };
    write_text(&assets.join("conversion_run.json"), &dumps_indent2(&info))?;
    log(format!("Conversion complete in {:.1}s", started.elapsed().as_secs_f64()));
    Ok(skipped)
}

#[cfg(test)]
mod position_offset_tests {
    use super::*;

    fn stage() -> Option<(PathBuf, Vec<u8>)> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3)?.to_path_buf();
        let bytes = fs::read(root.join("game_data/packs/3d/bg/t021_001a/t021_001a.bch")).ok()?;
        Some((root, bytes))
    }

    /// The Other Side - Area 1: its 13 parts are stored around their own centres, and the ground was drawn in pieces.
    #[test]
    fn parts_sit_where_the_game_puts_them() {
        let Some((_, bytes)) = stage() else { return };
        let parser = crate::bch::BchParser::new(&bytes, None).unwrap();
        assert!(parser.has_position_offsets());
        let model = parser.parse_model("t021_001a", &crate::bch::Maps::default()).unwrap().unwrap();
        let moved = model.meshes.iter().filter(|m| m.position_offset != [0.0; 3]).count();
        assert!(moved >= 10, "{moved}");
        // the same places as the second reader of the format
        let (g, root) = crate::spica::open(&bytes).unwrap();
        let theirs = crate::rig::meshes(&g, crate::rig::items(&g, root, "Models")[0], &[]);
        for m in model.meshes.iter().filter(|m| m.position_offset != [0.0; 3]) {
            let near = |t: &crate::rig::Mesh| t.verts.len() == m.positions.len() && t.verts.iter().zip(&m.positions).all(|(a, b)| (0..3).all(|k| (a.pos[k] as f64 - b[k]).abs() < 0.01));
            assert!(theirs.iter().any(near), "{}", m.name);
        }
    }

    /// Which models a refresh from rev 2 makes again (`cargo test which_models -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn which_models_have_offsets() {
        let Some((root, _)) = stage() else { return };
        let t = Instant::now();
        let data = root.join("game_data");
        let mut files = rglob_with_size(&data.join("packs"), "bch");
        files.extend(rglob_with_size(&data.join("romfs"), "bch"));
        let n = files.len();
        let mut hit: Vec<String> = files.into_par_iter().filter(|(s, _)| fs::read(s).is_ok_and(|b| crate::bch::BchParser::new(&b, None).is_ok_and(|p| p.has_position_offsets()))).map(|(s, _)| rel_str(&s, &data)).collect();
        hit.sort();
        println!("{} of {n} in {:.1}s: {}", hit.len(), t.elapsed().as_secs_f64(), hit.join(" "));
    }
}
