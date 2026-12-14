//! Rigged glTF (.glb) export for Blender: `tools/export_glb.py` + `tools/glb_face_composite.py`.
//!
//! SpicaRef (tools/spica_ref, .NET) writes the skeleton, skin weights, textures and the motion sets that work on the
//! rig (game_assets/animations/compat.json). Its glTF writer samples one texture unit of a multi-texture face
//! material (the eye atlas), so the mouth lands on the atlas' black separator; the model export already bakes eyes,
//! mouth and skin into one `<skin>_composite.png` with its own per-corner UVs. [`face_composite`] copies those onto
//! the matching glb primitive (same triangles, found by comparing corner positions): the primitive is un-welded to
//! one vertex per corner and gets the composite as its base colour.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::json::{self, Py};
use crate::tools::ToolOut;

fn spica_exe(root: &Path) -> PathBuf {
    crate::anim_compat::spica_exe(root)
}

/// The model family's motion-set prefix (same rule as the viewer's model_anim.rs): cha01xxx -> pc001_, m043x -> m043_.
pub fn motion_key(model: &str) -> Option<String> {
    let m = model.to_lowercase();
    for (prefix, width, fmt) in [("ani", 5, "a"), ("cha", 2, "pc"), ("m", 3, "m"), ("r", 3, "r")] {
        if let Some(rest) = m.strip_prefix(prefix) {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.len() >= width {
                let n: u64 = digits[..width].parse().ok()?;
                return Some(format!("{fmt}{n:03}_"));
            }
            return None;
        }
    }
    None
}

fn rglob_named(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries.iter() {
            if e.file_name().to_string_lossy().eq_ignore_ascii_case(name) && e.path().is_file() {
                return Some(e.path());
            }
        }
        for e in entries.iter().rev() {
            if e.path().is_dir() {
                stack.push(e.path());
            }
        }
    }
    None
}

fn model_bch(packs: &Path, stem: &str) -> Result<PathBuf, String> {
    let p = packs.join("3d").join("model").join(stem).join(format!("{stem}.bch"));
    if p.is_file() {
        return Ok(p);
    }
    rglob_named(packs, &format!("{stem}.bch")).ok_or_else(|| format!("no BCH named {stem}.bch under game_data/packs"))
}

fn set_bch(packs: &Path, name: &str) -> Option<PathBuf> {
    if let Some(cs) = name.strip_prefix("cs/") {
        let p = packs.join(format!("{cs}.bch"));
        return p.is_file().then_some(p);
    }
    let mut bchs: Vec<PathBuf> = fs::read_dir(packs.join("3d").join("motion").join(name))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bch")))
        .collect();
    bchs.sort();
    bchs.into_iter().next()
}

/// The model family's own sets, one outfit/weapon variant per set kind; without any, every fully working set (12).
fn default_sets(stem: &str, sets: &Py) -> Vec<String> {
    let motion: Vec<&String> = sets.items().iter().map(|(k, _)| k).filter(|k| !k.starts_with("cs/")).collect();
    let key = motion_key(stem);
    let mut fam: Vec<&String> = motion.iter().copied().filter(|s| key.as_ref().is_some_and(|k| s.starts_with(k.as_str()))).collect();
    if !fam.is_empty() {
        fam.sort();
        // pc001_001_fld, pc001_002_fld, ... are the same clips per outfit/weapon: keep the first of each kind
        let variant = |s: &str| -> String {
            // re.sub(r"_\d{3}(?=_)", "", s)
            let b = s.as_bytes();
            let mut out = String::new();
            let mut i = 0;
            while i < b.len() {
                if b[i] == b'_' && i + 4 < b.len() && b[i + 1..i + 4].iter().all(u8::is_ascii_digit) && b[i + 4] == b'_' {
                    i += 4;
                    continue;
                }
                out.push(b[i] as char);
                i += 1;
            }
            out
        };
        let mut seen = std::collections::HashSet::new();
        return fam.into_iter().filter(|s| seen.insert(variant(s))).cloned().collect();
    }
    let mut all: Vec<&String> = motion.into_iter().filter(|s| sets.get(s).and_then(Py::as_str) == Some("*")).collect();
    all.sort();
    all.into_iter().take(12).cloned().collect()
}

/// Options of `export_glb.py`.
#[derive(Default)]
pub struct Options {
    pub sets: Option<Vec<String>>,
    pub extra: Vec<String>,
    pub all: bool,
    pub cutscenes: bool,
    pub outlines: bool,
    pub out: Option<PathBuf>,
}

/// Exports one model to `<out>/<stem>.glb` (default game_assets/blender). Returns the summary lines.
pub fn export(root: &Path, stem: &str, o: &Options) -> Result<(PathBuf, Vec<String>), String> {
    let root = &std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let compat_path = root.join("game_assets").join("animations").join("compat.json");
    if !compat_path.is_file() {
        return Err("game_assets/animations/compat.json missing: run dqxi anim-compat".into());
    }
    let exe = spica_exe(root);
    if !exe.is_file() {
        return Err("build tools/spica_ref first: dotnet build tools/spica_ref -c Release".into());
    }
    let compat = json::load_file(&compat_path)?;
    let packs = root.join("game_data").join("packs");
    let out_dir = o.out.clone().unwrap_or_else(|| root.join("game_assets").join("blender"));
    fs::create_dir_all(&out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let empty = Py::dict();
    let sets = compat
        .get("models")
        .and_then(|m| m.get(stem))
        .and_then(Py::as_int)
        .and_then(|si| compat.get("skeletons")?.as_list()?.get(si as usize)?.get("sets"))
        .unwrap_or(&empty);
    let has = |s: &str| sets.get(s).is_some();
    let mut chosen: Vec<String> = if let Some(list) = &o.sets {
        let bad: Vec<&String> = list.iter().filter(|s| !has(s)).collect();
        if !bad.is_empty() {
            return Err(format!("{stem}: not working on this rig: {} (see --list)", bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
        }
        list.clone()
    } else if o.all {
        sets.items().iter().map(|(k, _)| k.clone()).filter(|k| !k.starts_with("cs/")).collect()
    } else {
        default_sets(stem, sets)
    };
    for s in &o.extra {
        if has(s) && !chosen.contains(s) {
            chosen.push(s.clone());
        }
    }
    if o.cutscenes {
        for (s, _) in sets.items() {
            if s.starts_with("cs/") && !chosen.contains(s) {
                chosen.push(s.clone());
            }
        }
    }
    let mut msg = vec![];
    let mut lines = vec![];
    for s in &chosen {
        let Some(bch) = set_bch(&packs, s) else {
            msg.push(format!("   skip {s}: no BCH found"));
            continue;
        };
        // action names "<set>/<clip>": the same clip name occurs in many sets
        let label = s.rsplit('/').next().unwrap_or(s);
        match sets.get(s) {
            Some(Py::Str(star)) if star == "*" => lines.push(format!("{}\t*\t{label}", bch.display())),
            Some(Py::List(clips)) => {
                for c in clips {
                    lines.push(format!("{}\t{}\t{label}", bch.display(), c.as_str().unwrap_or("")));
                }
            }
            _ => {}
        }
    }
    let lst = out_dir.join(format!("{stem}.anims.txt"));
    fs::write(&lst, lines.join("\n")).map_err(|e| format!("{}: {e}", lst.display()))?;
    let out = out_dir.join(format!("{stem}.glb"));
    let mut cmd = Command::new(&exe);
    cmd.arg("gltf").arg(model_bch(&packs, stem)?).arg(&out).arg(&lst);
    if o.outlines {
        cmd.arg("--outlines");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let r = cmd.output().map_err(|e| format!("cannot run SpicaRef: {e}"));
    let _ = fs::remove_file(&lst);
    let r = r?;
    let stdout = String::from_utf8_lossy(&r.stdout);
    let mut notes: Vec<String> = stdout.lines().filter(|l| l.contains("->")).map(str::to_string).collect();
    if !r.status.success() || !out.is_file() {
        let err = String::from_utf8_lossy(&r.stderr);
        let tail = &err[err.len().saturating_sub(2000)..];
        return Err(format!("{stem}: SpicaRef gltf failed\n{tail}"));
    }
    match face_composite(root, &out) {
        Ok(face) if !face.is_empty() => notes.push(face),
        Ok(_) => {}
        Err(e) => notes.push(format!("face composite skipped: {e}")), // the plain glb is still usable
    }
    let size = fs::metadata(&out).map(|m| m.len() / 1024).unwrap_or(0);
    let tail: Vec<&str> = notes.iter().rev().take(2).rev().map(String::as_str).collect();
    msg.push(format!(
        "{stem}: sets {}\n   {} ({size} KB)",
        if chosen.is_empty() { "(none)".to_string() } else { chosen.join(", ") },
        tail.join("; ")
    ));
    Ok((out, msg))
}

// ------------------------------------------------------------------------------------- face composite

const ARRAY_BUFFER: i64 = 34962;
const ELEMENT_ARRAY_BUFFER: i64 = 34963;

fn ncomp(t: &str) -> Result<usize, String> {
    Ok(match t {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" => 4,
        _ => return Err(format!("accessor type {t}")),
    })
}

fn csize(ctype: i64) -> Result<usize, String> {
    Ok(match ctype {
        5126 | 5125 => 4,
        5123 => 2,
        5121 => 1,
        _ => return Err(format!("component type {ctype}")),
    })
}

/// One accessor's rows as raw bytes per row, plus (component type, type name).
fn read_acc(g: &Py, blob: &[u8], i: i64) -> Result<(Vec<Vec<u8>>, i64, String), String> {
    let a = g.get("accessors").and_then(Py::as_list).and_then(|l| l.get(i as usize)).ok_or("accessor out of range")?;
    let views = g.get("bufferViews").and_then(Py::as_list).ok_or("no bufferViews")?;
    let bv = a.get("bufferView").and_then(Py::as_int).and_then(|v| views.get(v as usize)).ok_or("bufferView out of range")?;
    let typ = a.get("type").and_then(Py::as_str).unwrap_or("").to_string();
    let ctype = a.get("componentType").and_then(Py::as_int).unwrap_or(0);
    let (n, cs) = (ncomp(&typ)?, csize(ctype)?);
    let off = (bv.get("byteOffset").and_then(Py::as_int).unwrap_or(0) + a.get("byteOffset").and_then(Py::as_int).unwrap_or(0)) as usize;
    if let Some(stride) = bv.get("byteStride").and_then(Py::as_int).filter(|&s| s != 0)
        && stride as usize != n * cs
    {
        return Err("strided accessor".into());
    }
    let count = a.get("count").and_then(Py::as_int).unwrap_or(0) as usize;
    let row = n * cs;
    let end = off + count * row;
    if end > blob.len() {
        return Err("accessor out of buffer".into());
    }
    Ok(((0..count).map(|r| blob[off + r * row..off + (r + 1) * row].to_vec()).collect(), ctype, typ))
}

fn index_values(rows: &[Vec<u8>], ctype: i64) -> Vec<usize> {
    rows.iter()
        .map(|r| match ctype {
            5125 => u32::from_le_bytes(r[..4].try_into().unwrap()) as usize,
            5123 => u16::from_le_bytes(r[..2].try_into().unwrap()) as usize,
            _ => r[0] as usize,
        })
        .collect()
}

fn f32s(row: &[u8]) -> Vec<f32> {
    row.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
}

struct Glb {
    g: Py,
    blob: Vec<u8>,
}

impl Glb {
    fn list_mut(&mut self, key: &str) -> &mut Vec<Py> {
        if self.g.get(key).is_none() {
            self.g.set(key, Py::List(vec![]));
        }
        match self.g.get_mut(key) {
            Some(Py::List(l)) => l,
            _ => unreachable!("{key} is a list"),
        }
    }

    fn add_view(&mut self, data: &[u8], target: Option<i64>) -> i64 {
        while !self.blob.len().is_multiple_of(4) {
            self.blob.push(0);
        }
        let mut view = Py::dict();
        view.set("buffer", 0i64).set("byteOffset", self.blob.len()).set("byteLength", data.len());
        if let Some(t) = target {
            view.set("target", t);
        }
        self.blob.extend_from_slice(data);
        let views = self.list_mut("bufferViews");
        views.push(view);
        views.len() as i64 - 1
    }

    fn add_acc(&mut self, rows: &[Vec<u8>], ctype: i64, typ: &str, target: i64, minmax: bool) -> i64 {
        let data: Vec<u8> = rows.concat();
        let view = self.add_view(&data, Some(target));
        let mut a = Py::dict();
        a.set("bufferView", view).set("componentType", ctype).set("count", rows.len()).set("type", typ);
        if minmax {
            // float32 rows: arr.min(0).tolist()
            let vals: Vec<Vec<f32>> = rows.iter().map(|r| f32s(r)).collect();
            let n = vals.first().map(Vec::len).unwrap_or(0);
            let col = |c: usize, pick: fn(f32, f32) -> f32| vals.iter().map(|v| v[c]).reduce(pick).unwrap_or(0.0);
            a.set("min", Py::List((0..n).map(|c| Py::Float(col(c, f32::min) as f64)).collect()));
            a.set("max", Py::List((0..n).map(|c| Py::Float(col(c, f32::max) as f64)).collect()));
        }
        let accs = self.list_mut("accessors");
        accs.push(a);
        accs.len() as i64 - 1
    }
}

/// Swaps the model export's baked face composites into a SpicaRef .glb (`glb_face_composite.apply`). Returns
/// "baked face composite on <meshes>", or "" when there is nothing to do.
pub fn face_composite(root: &Path, glb: &Path) -> Result<String, String> {
    let stem = glb.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let Some(src) = rglob_named(&root.join("game_assets").join("models"), &format!("{stem}.gltf")) else { return Ok(String::new()) };
    let sg = json::load_file(&src)?;
    let sblob = fs::read(src.with_extension("bin")).map_err(|e| format!("{}: {e}", src.display()))?;
    let src_dir = src.parent().unwrap_or(Path::new(".")).to_path_buf();
    let list = |v: &Py, k: &str| -> Vec<Py> { v.get(k).and_then(Py::as_list).map(<[Py]>::to_vec).unwrap_or_default() };
    // model-export primitives whose material samples a *_composite image
    let (materials, textures, images) = (list(&sg, "materials"), list(&sg, "textures"), list(&sg, "images"));
    let mut comp: Vec<(Py, String, Option<i64>)> = vec![];
    for m in list(&sg, "meshes") {
        for p in list(&m, "primitives") {
            let Some(mat) = p.get("material").and_then(Py::as_int).and_then(|i| materials.get(i as usize)) else { continue };
            let Some(tex) = mat.get("pbrMetallicRoughness").and_then(|r| r.get("baseColorTexture")) else { continue };
            let Some(t) = tex.get("index").and_then(Py::as_int).and_then(|i| textures.get(i as usize)) else { continue };
            let Some(uri) = t.get("source").and_then(Py::as_int).and_then(|i| images.get(i as usize)).and_then(|im| im.get("uri")).and_then(Py::as_str) else {
                continue;
            };
            if uri.ends_with("_composite.png") && src_dir.join(uri).is_file() {
                comp.push((p.clone(), uri.to_string(), t.get("sampler").and_then(Py::as_int)));
            }
        }
    }
    if comp.is_empty() {
        return Ok(String::new());
    }

    let d = fs::read(glb).map_err(|e| format!("{}: {e}", glb.display()))?;
    let u32at = |o: usize| -> Result<usize, String> { Ok(u32::from_le_bytes(d.get(o..o + 4).ok_or("short glb")?.try_into().unwrap()) as usize) };
    let jlen = u32at(12)?;
    let g = json::loads(std::str::from_utf8(d.get(20..20 + jlen).ok_or("short glb")?).map_err(|e| e.to_string())?)?;
    let blen = u32at(20 + jlen)?;
    let blob = d.get(28 + jlen..28 + jlen + blen).ok_or("short glb")?.to_vec();
    let mut glb_doc = Glb { g, blob };

    let mut done = vec![];
    for (sp, uri, sampler) in &comp {
        let attr = |p: &Py, k: &str| p.get("attributes").and_then(|a| a.get(k)).and_then(Py::as_int);
        let (srows, sct, _) = read_acc(&sg, &sblob, sp.get("indices").and_then(Py::as_int).ok_or("primitive without indices")?)?;
        let sidx = index_values(&srows, sct);
        let (spos_all, _, _) = read_acc(&sg, &sblob, attr(sp, "POSITION").ok_or("no POSITION")?)?;
        let (suv_all, _, _) = read_acc(&sg, &sblob, attr(sp, "TEXCOORD_0").ok_or("no TEXCOORD_0")?)?;
        let spos: Vec<Vec<f32>> = sidx.iter().map(|&i| f32s(&spos_all[i])).collect();
        let suv: Vec<Vec<u8>> = sidx.iter().map(|&i| suv_all[i].clone()).collect();

        // the glb primitive with the same triangles (corner positions within 1e-4)
        let mut target: Option<(usize, usize, Vec<usize>)> = None;
        'search: for (mi, m) in list(&glb_doc.g, "meshes").iter().enumerate() {
            for (pi, p) in list(m, "primitives").iter().enumerate() {
                if attr(p, "JOINTS_0").is_none() {
                    continue;
                }
                let (irows, ict, _) = read_acc(&glb_doc.g, &glb_doc.blob, p.get("indices").and_then(Py::as_int).ok_or("primitive without indices")?)?;
                let idx = index_values(&irows, ict);
                if idx.len() != sidx.len() {
                    continue;
                }
                let (pos, _, _) = read_acc(&glb_doc.g, &glb_doc.blob, attr(p, "POSITION").ok_or("no POSITION")?)?;
                let mut worst = 0f32;
                for (k, &i) in idx.iter().enumerate() {
                    for (a, b) in f32s(&pos[i]).iter().zip(&spos[k]) {
                        worst = worst.max((a - b).abs());
                    }
                }
                if worst < 1e-4 {
                    target = Some((mi, pi, idx));
                    break 'search;
                }
            }
        }
        let Some((mi, pi, idx)) = target else { continue };
        let prim = |g: &Py| list(&list(g, "meshes")[mi], "primitives")[pi].clone();
        let mut p = prim(&glb_doc.g);
        let mut attrs = p.get("attributes").cloned().unwrap_or_else(Py::dict);
        for key in ["POSITION", "NORMAL", "JOINTS_0", "WEIGHTS_0"] {
            let Some(ai) = attrs.get(key).and_then(Py::as_int) else { continue };
            let (rows, ct, typ) = read_acc(&glb_doc.g, &glb_doc.blob, ai)?;
            let picked: Vec<Vec<u8>> = idx.iter().map(|&i| rows[i].clone()).collect();
            let new = glb_doc.add_acc(&picked, ct, &typ, ARRAY_BUFFER, key == "POSITION");
            attrs.set(key, new);
        }
        let uv = glb_doc.add_acc(&suv, 5126, "VEC2", ARRAY_BUFFER, false);
        attrs.set("TEXCOORD_0", uv);
        p.set("attributes", attrs);
        let seq: Vec<Vec<u8>> = (0..idx.len() as u32).map(|i| i.to_le_bytes().to_vec()).collect();
        let indices = glb_doc.add_acc(&seq, 5125, "SCALAR", ELEMENT_ARRAY_BUFFER, false);
        p.set("indices", indices);
        // composite image + texture + a material copy
        let png = fs::read(src_dir.join(uri)).map_err(|e| format!("{uri}: {e}"))?;
        let img_view = glb_doc.add_view(&png, None);
        let mut image = Py::dict();
        image.set("name", &uri[..uri.len() - 4]).set("mimeType", "image/png").set("bufferView", img_view);
        let images = glb_doc.list_mut("images");
        images.push(image);
        let image_index = images.len() as i64 - 1;
        let sampler_src = list(&sg, "samplers").get(sampler.unwrap_or(0) as usize).cloned().ok_or("sampler out of range")?;
        let samplers = glb_doc.list_mut("samplers");
        samplers.push(sampler_src);
        let sampler_index = samplers.len() as i64 - 1;
        let mut texture = Py::dict();
        texture.set("source", image_index).set("sampler", sampler_index);
        let textures = glb_doc.list_mut("textures");
        textures.push(texture);
        let texture_index = textures.len() as i64 - 1;
        let mat_index = p.get("material").and_then(Py::as_int).ok_or("primitive without material")?;
        let mut mat = list(&glb_doc.g, "materials").get(mat_index as usize).cloned().ok_or("material out of range")?;
        let mut base = Py::dict();
        base.set("index", texture_index);
        let mut pbr = mat.get("pbrMetallicRoughness").cloned().unwrap_or_else(Py::dict);
        pbr.set("baseColorTexture", base);
        mat.set("pbrMetallicRoughness", pbr);
        let materials = glb_doc.list_mut("materials");
        materials.push(mat);
        p.set("material", materials.len() as i64 - 1);
        // write the primitive back
        if let Some(Py::List(meshes)) = glb_doc.g.get_mut("meshes")
            && let Some(Py::List(prims)) = meshes[mi].get_mut("primitives")
        {
            prims[pi] = p;
        }
        let name = list(&glb_doc.g, "meshes")[mi].get("name").and_then(Py::as_str).unwrap_or("?").to_string();
        done.push(name);
    }
    if done.is_empty() {
        return Ok(String::new());
    }

    let blob_len = glb_doc.blob.len();
    if let Some(Py::List(buffers)) = glb_doc.g.get_mut("buffers")
        && let Some(b) = buffers.first_mut()
    {
        b.set("byteLength", blob_len);
    }
    let mut js = json::dumps_tight(&glb_doc.g, true).into_bytes();
    while !js.len().is_multiple_of(4) {
        js.push(b' ');
    }
    let mut blob = glb_doc.blob;
    while !blob.len().is_multiple_of(4) {
        blob.push(0);
    }
    let mut out = b"glTF".to_vec();
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&((12 + 8 + js.len() + 8 + blob.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(js.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&js);
    out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&blob);
    fs::write(glb, out).map_err(|e| format!("{}: {e}", glb.display()))?;
    Ok(format!("baked face composite on {}", done.join(", ")))
}

/// `export_glb.py <models...> [--sets a,b] [--with a,b] [--all] [--cutscenes] [--outlines] [--list] [--out DIR]`.
pub fn run_cli(root: &Path, args: &[String]) -> ToolOut {
    let fail = |msg: String| ToolOut { stdout: String::new(), stderr: msg + "\n", code: 1 };
    let mut o = Options::default();
    let (mut models, mut list_only) = (vec![], false);
    let split = |v: &str| v.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect::<Vec<_>>();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sets" | "--with" | "--out" => {
                let Some(v) = it.next() else { return fail(format!("{a} needs a value")) };
                match a.as_str() {
                    "--sets" => o.sets = Some(split(v)),
                    "--with" => o.extra = split(v),
                    _ => o.out = Some(root.join(v)),
                }
            }
            "--all" => o.all = true,
            "--cutscenes" => o.cutscenes = true,
            "--outlines" => o.outlines = true,
            "--list" => list_only = true,
            s if s.starts_with("--") => return fail(format!("unrecognized argument {s}")),
            s => models.push(s.to_string()),
        }
    }
    if models.is_empty() {
        return fail("export_glb: model stems required (e.g. cha01000a_h)".into());
    }
    let mut stdout = String::new();
    if list_only {
        let compat = match json::load_file(&root.join("game_assets").join("animations").join("compat.json")) {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        for stem in &models {
            let empty = Py::dict();
            let sets = compat
                .get("models")
                .and_then(|m| m.get(stem))
                .and_then(Py::as_int)
                .and_then(|si| compat.get("skeletons")?.as_list()?.get(si as usize)?.get("sets"))
                .unwrap_or(&empty);
            stdout += &format!("{stem}: {} working sets\n", sets.items().len());
            for (k, v) in sets.items() {
                let what = match v {
                    Py::Str(s) if s == "*" => "all clips".to_string(),
                    Py::List(l) => format!("{} clips", l.len()),
                    _ => String::new(),
                };
                stdout += &format!("   {k:40} {what}\n");
            }
        }
        return ToolOut { stdout, stderr: String::new(), code: 0 };
    }
    for stem in &models {
        match export(root, stem, &o) {
            Ok((_, msg)) => {
                for m in msg {
                    stdout += &m;
                    stdout.push('\n');
                }
            }
            Err(e) => return ToolOut { stdout, stderr: e + "\n", code: 1 },
        }
    }
    ToolOut { stdout, stderr: String::new(), code: 0 }
}
