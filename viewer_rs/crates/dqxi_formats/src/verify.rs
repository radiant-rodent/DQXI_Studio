//! Integrity checks of the converted asset tree, run by the Playtest panel's deep checks:
//! `tools/verify_assets.py` (open a sample of every asset family) and `tools/verify_model_textures.py`
//! (every exported model's texture references against the material map). Reports go to `audit/`.
//!
//! The asset sample is evenly spaced over the sorted files (Python drew it with `random.seed(1)`), so the
//! files checked differ from the Python tool's; the checks themselves are the same.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::convert::rglob;

/// A finished check: exit status, one line per group, and the report written to `audit/`.
pub struct Outcome {
    pub ok: bool,
    pub lines: Vec<String>,
}

fn sample(paths: &[PathBuf], n: usize) -> Vec<&PathBuf> {
    if paths.len() <= n || n == 0 {
        return paths.iter().collect();
    }
    (0..n).map(|i| &paths[i * paths.len() / n]).collect()
}

fn check_png(path: &Path) -> Option<String> {
    let run = || -> Result<(), String> {
        let f = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut reader = png::Decoder::new(std::io::BufReader::new(f)).read_info().map_err(|e| e.to_string())?;
        let mut buf = vec![0; reader.output_buffer_size().ok_or("image too large")?];
        reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
        Ok(())
    };
    run().err()
}

fn check_json(path: &Path) -> Option<String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return Some(e.to_string()),
    };
    serde_json::from_str::<Value>(&text).err().map(|e| e.to_string())
}

/// A 16-bit PCM WAV with at least one frame.
fn check_wav(path: &Path) -> Option<String> {
    let data = match fs::read(path) {
        Ok(d) => d,
        Err(e) => return Some(e.to_string()),
    };
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Some("file does not start with RIFF id".into());
    }
    let (mut pos, mut block_align, mut width, mut frames) = (12usize, 0u16, None, None);
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body = &data[pos + 8..(pos + 8 + size).min(data.len())];
        if id == b"fmt " && body.len() >= 16 {
            block_align = u16::from_le_bytes(body[12..14].try_into().unwrap());
            width = Some(u16::from_le_bytes(body[14..16].try_into().unwrap()).div_ceil(8));
        } else if id == b"data" {
            frames = Some(if block_align > 0 { size / block_align as usize } else { 0 });
        }
        pos += 8 + size + (size & 1);
    }
    match (width, frames) {
        (None, _) => Some("fmt chunk missing".into()),
        (_, None) => Some("data chunk missing".into()),
        (_, Some(0)) => Some("no audio frames".into()),
        (Some(w), _) if w != 2 => Some(format!("unexpected sample width {w}")),
        _ => None,
    }
}

/// Disassembled Squirrel script: UTF-8 text opening with a function header.
fn check_nut(path: &Path) -> Option<String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return Some(e.to_string()),
    };
    if !text.to_lowercase().starts_with("function '") {
        return Some("missing 'function' header".into());
    }
    if !text.contains('{') || !text.contains('}') {
        return Some("unbalanced function body".into());
    }
    None
}

fn check_gltf(path: &Path) -> Option<String> {
    let data: Value = match fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())) {
        Ok(v) => v,
        Err(e) => return Some(e),
    };
    if data.pointer("/asset/version").and_then(Value::as_str) != Some("2.0") {
        return Some("not glTF 2.0".into());
    }
    let buffers = data.get("buffers").and_then(Value::as_array).cloned().unwrap_or_default();
    if buffers.is_empty() {
        return Some("no buffers".into());
    }
    for b in &buffers {
        if let Some(uri) = b.get("uri").and_then(Value::as_str).filter(|u| !u.starts_with("data:")) {
            let p = path.parent().unwrap_or(Path::new(".")).join(uri);
            let Ok(meta) = fs::metadata(&p) else { return Some(format!("missing buffer {uri}")) };
            if Some(meta.len()) != b.get("byteLength").and_then(Value::as_u64) {
                return Some(format!("buffer size mismatch {uri}"));
            }
        }
    }
    for mesh in data.get("meshes").and_then(Value::as_array).into_iter().flatten() {
        for prim in mesh.get("primitives").and_then(Value::as_array).into_iter().flatten() {
            if prim.pointer("/attributes/POSITION").is_none() {
                return Some("primitive without POSITION".into());
            }
        }
    }
    None
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// `verify_assets.py --sample N`: writes `audit/ASSET_VERIFICATION.json`.
pub fn assets(root: &Path, sample_size: usize) -> Result<Outcome, String> {
    let assets = root.join("game_assets");
    let manifest = read_json(&root.join("game_data").join("manifest.json"))?;
    let arcs = read_json(&root.join("game_data").join("arcs").join("summary.json"))?;
    let num = |v: &Value, path: &str| v.pointer(path).and_then(Value::as_u64).unwrap_or(0);
    let maps_expected = fs::read_dir(root.join("game_data").join("packs").join("level3d"))
        .map(|rd| rd.flatten().filter(|e| e.path().join("level3d.bxon").is_file()).count() as u64)
        .unwrap_or(0);
    let expected: Vec<(&str, u64)> = vec![
        ("textures", num(&arcs, "/by_extension/.bflim")),
        ("layouts", num(&arcs, "/by_extension/.bflyt") + num(&arcs, "/by_extension/.bflan")),
        ("scripts", num(&manifest, "/member_extensions/cnut")),
        ("tables", num(&manifest, "/member_extensions/bxon")),
        ("audio", 5877),
        ("maps", maps_expected),
        ("models", 4779),
    ];
    let scene_files = fs::read_dir(assets.join("maps"))
        .map(|rd| {
            let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("scene.json")).filter(|p| p.is_file()).collect();
            v.sort();
            v
        })
        .unwrap_or_default();
    type Check = fn(&Path) -> Option<String>;
    let groups: Vec<(&str, Vec<PathBuf>, Check)> = vec![
        ("textures", rglob(&assets.join("textures"), "png"), check_png),
        ("layouts", rglob(&assets.join("layouts"), "json"), check_json),
        ("models", rglob(&assets.join("models"), "gltf"), check_gltf),
        (
            "scripts",
            rglob(&assets.join("scripts"), "nut").into_iter().filter(|p| !p.to_string_lossy().ends_with(".decompiled.nut")).collect(),
            check_nut,
        ),
        ("tables", rglob(&assets.join("tables"), "json"), check_json),
        ("audio", rglob(&assets.join("audio"), "wav"), check_wav),
        ("maps", scene_files, check_json),
    ];
    let mut errors = vec![];
    let mut group_report = Map::new();
    let mut lines = vec![];
    let mut ok = true;
    for (name, paths, check) in &groups {
        let exp = expected.iter().find(|(n, _)| n == name).map(|(_, e)| *e);
        let (mut checked, mut bad) = (0, 0);
        for p in sample(paths, sample_size) {
            checked += 1;
            if let Some(err) = check(p) {
                bad += 1;
                if errors.len() < 100 {
                    errors.push(json!({"group": name, "file": p.display().to_string(), "error": err}));
                }
            }
        }
        ok &= bad == 0 && exp.is_none_or(|e| paths.len() as u64 >= e);
        group_report.insert(name.to_string(), json!({"files": paths.len(), "expected": exp, "checked": checked, "errors": bad}));
        lines.push(format!(
            "{name:10} files={:6} expected={} checked={checked:4} errors={bad}",
            paths.len(),
            exp.map(|e| e.to_string()).unwrap_or("None".into())
        ));
    }
    let report = json!({
        "expected": expected.iter().map(|(n, e)| (n.to_string(), json!(e))).collect::<Map<_, _>>(),
        "groups": group_report,
        "errors": errors,
        "ok": ok,
    });
    let audit = root.join("audit");
    fs::create_dir_all(&audit).map_err(|e| e.to_string())?;
    let out = audit.join("ASSET_VERIFICATION.json");
    fs::write(&out, serde_json::to_string_pretty(&report).unwrap()).map_err(|e| format!("{}: {e}", out.display()))?;
    lines.push(format!("OK={}  ->  audit/ASSET_VERIFICATION.json", if ok { "True" } else { "False" }));
    Ok(Outcome { ok, lines })
}

/// The texture a draw's colour combiner samples (`model_tool.draw_texture`).
fn draw_texture(entry: &Value) -> String {
    let tex = |u: usize| entry.get(format!("tex{u}")).and_then(Value::as_str).unwrap_or("").to_string();
    match crate::bch::draw_layers(entry) {
        Ok((Some(colour), _)) => tex(colour),
        _ => crate::bch::pick_diffuse(&tex(0), &tex(1)),
    }
}

/// `verify_model_textures.py`: writes `audit/MODEL_TEXTURE_VERIFICATION.json`.
pub fn model_textures(root: &Path, max_report: usize) -> Result<Outcome, String> {
    let models = root.join("game_assets").join("models");
    let map_file = models.join("material_map.json.gz");
    let mut text = String::new();
    flate2::read::GzDecoder::new(fs::File::open(&map_file).map_err(|e| format!("missing {}: {e}", map_file.display()))?)
        .read_to_string(&mut text)
        .map_err(|e| format!("{}: {e}", map_file.display()))?;
    let manifest: Map<String, Value> = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", map_file.display()))?;
    let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).display().to_string();
    let (mut total, mut bad, mut missing, mut no_source) = (0usize, vec![], vec![], vec![]);
    for mtl in rglob(&models, "mtl") {
        total += 1;
        // <category>/.../<stem>/<stem>.mtl -> game_data/<category>/.../<stem>.bch
        let r = mtl.strip_prefix(&models).unwrap_or(&mtl);
        let parent = r.parent().unwrap_or(Path::new(""));
        let category = parent.parent().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let key = format!(
            "game_data/{}/{}.bch",
            if category.is_empty() { "." } else { &category },
            parent.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        );
        let Some(entries) = manifest.get(&key).and_then(Value::as_array) else {
            no_source.push(rel(&mtl));
            continue;
        };
        let mut expected: BTreeSet<String> = BTreeSet::new();
        for e in entries {
            let has = |k: &str| e.get(k).and_then(Value::as_str).is_some_and(|s| !s.is_empty());
            if has("tex0") || has("tex1") {
                expected.insert(draw_texture(e));
            }
            // layered faces are baked into "<skin unit texture>_composite"
            for t in ["tex0", "tex1", "tex2"] {
                if let Some(name) = e.get(t).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    expected.insert(format!("{name}_composite"));
                }
            }
        }
        let body = fs::read(&mtl).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let used: BTreeSet<String> = body
            .lines()
            .filter_map(|l| l.trim_start().strip_prefix("map_Kd"))
            .filter(|rest| rest.starts_with([' ', '\t']))
            .map(|rest| Path::new(rest.trim()).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())
            .collect();
        let unexpected: Vec<&String> = used.iter().filter(|t| !t.is_empty() && !expected.contains(*t)).collect();
        if !unexpected.is_empty() {
            bad.push(json!({
                "model": parent.file_name().map(|n| n.to_string_lossy().into_owned()),
                "mtl": rel(&mtl),
                "unexpected": unexpected,
                "expected": expected,
            }));
        }
        for name in &used {
            let png = mtl.parent().unwrap().join(format!("{name}.png"));
            if fs::metadata(&png).map(|m| m.len() == 0).unwrap_or(true) {
                missing.push(rel(&png));
            }
        }
    }
    let ok = bad.is_empty() && missing.is_empty();
    let report = json!({
        "models": total,
        "manifest_entries": manifest.len(),
        "unexpected_texture_models": bad,
        "unexpected_texture_count": bad.len(),
        "missing_texture_files": missing,
        "missing_texture_file_count": missing.len(),
        "no_source_entry": no_source,
        "ok": ok,
    });
    let out = root.join("audit").join("MODEL_TEXTURE_VERIFICATION.json");
    fs::create_dir_all(out.parent().unwrap()).map_err(|e| e.to_string())?;
    fs::write(&out, serde_json::to_string_pretty(&report).unwrap()).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut lines = vec![format!(
        "models={total} manifest={} unexpected_models={} missing_files={} no_source={}",
        manifest.len(),
        bad.len(),
        missing.len(),
        no_source.len()
    )];
    for item in bad.iter().take(max_report) {
        lines.push(format!("  UNEXPECTED {}: {}", item["mtl"].as_str().unwrap_or(""), item["unexpected"]));
    }
    for p in missing.iter().take(max_report) {
        lines.push(format!("  MISSING {p}"));
    }
    lines.push(format!("{} -> {}", if ok { "OK" } else { "FAIL" }, out.display()));
    Ok(Outcome { ok, lines })
}

/// Parses every PACK/PACA file: problems as text, empty when all parse and have members.
pub fn packs(files: &[PathBuf]) -> Vec<String> {
    let mut problems = vec![];
    for f in files {
        let data = match fs::read(f) {
            Ok(d) => d,
            Err(e) => {
                problems.push(format!("{}: {e}", f.display()));
                continue;
            }
        };
        match std::panic::catch_unwind(|| crate::pack::Pack::parse(&data)) {
            Ok(Ok(p)) if p.entries.is_empty() => problems.push(format!("{}: PACK has no members", f.display())),
            Ok(Ok(_)) => {}
            Ok(Err(e)) => problems.push(format!("{}: {e}", f.display())),
            Err(_) => problems.push(format!("{}: malformed PACK (offsets out of range)", f.display())),
        }
    }
    problems
}

fn outcome_cli(r: Result<Outcome, String>) -> crate::tools::ToolOut {
    match r {
        Ok(o) => crate::tools::ToolOut { stdout: o.lines.join("\n") + "\n", stderr: String::new(), code: if o.ok { 0 } else { 1 } },
        Err(e) => crate::tools::ToolOut { stdout: String::new(), stderr: e + "\n", code: 1 },
    }
}

/// `verify_assets.py [--sample N]`
pub fn assets_cli(root: &Path, args: &[String]) -> crate::tools::ToolOut {
    let n = args.iter().position(|a| a == "--sample").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(100);
    outcome_cli(assets(root, n))
}

/// `verify_model_textures.py [--max-report N]`
pub fn model_textures_cli(root: &Path, args: &[String]) -> crate::tools::ToolOut {
    let n = args.iter().position(|a| a == "--max-report").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(200);
    outcome_cli(model_textures(root, n))
}
