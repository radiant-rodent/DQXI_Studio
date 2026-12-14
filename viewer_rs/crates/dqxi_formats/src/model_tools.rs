//! Model tools on the Rust SPICA port (RP3f part 3): ports of `tools/item_icon.py`, `tools/weapon_model.py` (with
//! `tools/sprite_mesh.py`) and `tools/level_model.py`. They build the same BchBuild specs the Python tools write and
//! run `spica::build` in-process instead of BchBuild.exe; `cmd_*` take the Python `main` arguments and return what it
//! prints (see `tools.rs`).

use std::path::{Path, PathBuf};

use crate::json::{self, Py};
use crate::level_tools::{abs, mkdirs, os_error, pstr, py_float, py_round, py_sum, read, write, write_text, Args, Exit, R};
use crate::pil::{self, Img};
use crate::pyrepr;

fn spica_err(prefix: &str) -> impl Fn(String) -> Exit + '_ {
    move |e| Exit::Sys(format!("{prefix}{e}"))
}

/// `Image.open(p).convert("RGBA")`
fn open_rgba(p: &Path) -> R<Img> {
    let (w, h, px) = crate::texture_write::read_png_rgba(p).map_err(Exit::Err)?;
    Ok(Img::rgba(w, h, px))
}

/// `img.save(p)` (PNG)
fn save_png(p: &Path, im: &Img) -> R<()> {
    crate::png_out::write_rgba(p, im.w as u32, im.h as u32, &im.px, &[]).map_err(Exit::Err)
}

fn copy(a: &Path, b: &Path) -> R<()> {
    std::fs::copy(a, b).map(|_| ()).map_err(|e| Exit::Err(os_error(&e, a)))
}

/// a `type=Path` argument: the text as given (for printing like `str(Path)`) and the path the tool opens
fn path_arg(root: &Path, text: &str) -> (PathBuf, PathBuf) {
    (PathBuf::from(text), abs(root, text))
}

// ---------------------------------------------------------------------------------------------- item_icon

/// `python -m tools.item_icon import PNG ICON [--smooth|--pixel] [--mod DIR] | reset ICON [--mod DIR]`
pub fn cmd_item_icon(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(args, &[("--mod", 1)], &["--smooth", "--pixel"])?;
    let cmd = a.choice(0, "cmd", &["import", "reset"])?;
    let (mod_text, mod_dir) = match a.opt("--mod") {
        Some(m) => path_arg(root, m),
        None => (root.join("mod"), root.join("mod")),
    };
    let preview = root.join("game_assets").join("textures").join("ui").join("item");
    if cmd == "reset" {
        let icon = a.pos.get(1).ok_or_else(|| Exit::Usage("the following arguments are required: icon".into()))?;
        if a.pos.len() > 2 {
            return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[2..].join(" "))));
        }
        let _ = std::fs::remove_file(mod_dir.join("romfs").join("ui").join("item").join(format!("{icon}.bch")));
        let keep = preview.join(format!("{icon}.retail.png"));
        if keep.is_file() {
            copy(&keep, &preview.join(format!("{icon}.png")))?;
            std::fs::remove_file(&keep).map_err(|e| Exit::Err(os_error(&e, &keep)))?;
        }
        return Ok(format!("icon {icon} back to retail\n"));
    }
    if a.flag("--smooth") && a.flag("--pixel") {
        return Err(Exit::Usage("argument --pixel: not allowed with argument --smooth".into()));
    }
    let (Some(png), Some(icon)) = (a.pos.get(1), a.pos.get(2)) else {
        return Err(Exit::Usage("the following arguments are required: png, icon".into()));
    };
    if a.pos.len() > 3 {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[3..].join(" "))));
    }
    let src = root.join("game_data").join("romfs").join("ui").join("item").join(format!("{icon}.bch"));
    if !src.is_file() {
        return Err(Exit::Sys(format!("no icon file {}: pick an existing icon to take over", pstr(src.strip_prefix(root).unwrap_or(&src)))));
    }
    let img = open_rgba(&abs(root, png))?;
    let smooth = if a.flag("--smooth") { true } else if a.flag("--pixel") { false } else { img.w.max(img.h) > 64 };
    let img = if smooth { pil::resize_lanczos(&img, 64, 64) } else { pil::resize_nearest(&img, 64, 64) };
    let work = root.join("build").join("item_icons");
    mkdirs(&work)?;
    let scaled = work.join(format!("{icon}.png"));
    save_png(&scaled, &img)?;
    let rel_out = mod_text.join("romfs").join("ui").join("item").join(format!("{icon}.bch"));
    let out = mod_dir.join("romfs").join("ui").join("item").join(format!("{icon}.bch"));
    mkdirs(out.parent().unwrap())?;
    let (bytes, _) = crate::spica::build::retex(&read(&src)?, &scaled.to_string_lossy(), "RGBA8").map_err(spica_err("BchBuild retex failed:\n"))?;
    write(&out, &bytes)?;
    mkdirs(&preview)?;
    let keep = preview.join(format!("{icon}.retail.png"));
    let cur = preview.join(format!("{icon}.png"));
    if cur.is_file() && !keep.is_file() {
        copy(&cur, &keep)?;
    }
    copy(&scaled, &cur)?;
    Ok(format!("icon {icon} -> {}\n", pstr(&rel_out)))
}

// ---------------------------------------------------------------------------------------------- sprite_mesh

type Quad = ([[f64; 3]; 4], [[f64; 2]; 4], [i64; 3]);

/// `sprite_mesh.sprite_quads`: front / back quads per opaque pixel and side quads on edges to transparent pixels
pub fn sprite_quads(im: &Img) -> Vec<Quad> {
    let (w, h) = (im.w as i64, im.h as i64);
    let solid = |x: i64, y: i64| 0 <= x && x < w && 0 <= y && y < h && im.px[((y * w + x) * 4 + 3) as usize] > 0;
    let mut quads = vec![];
    for y in 0..h {
        for x in 0..w {
            if !solid(x, y) {
                continue;
            }
            let (x0, x1) = (x as f64, (x + 1) as f64);
            let (y0, y1) = ((h - 1 - y) as f64, (h - y) as f64);
            let (wf, hf) = (w as f64, h as f64);
            let (u0, u1, v0, v1) = (x as f64 / wf, (x + 1) as f64 / wf, y as f64 / hf, (y + 1) as f64 / hf);
            let uc = [(u0 + u1) / 2.0, (v0 + v1) / 2.0];
            quads.push(([[x0, y1, 0.5], [x0, y0, 0.5], [x1, y0, 0.5], [x1, y1, 0.5]], [[u0, v0], [u0, v1], [u1, v1], [u1, v0]], [0, 0, 1]));
            quads.push(([[x1, y1, -0.5], [x1, y0, -0.5], [x0, y0, -0.5], [x0, y1, -0.5]], [[u1, v0], [u1, v1], [u0, v1], [u0, v0]], [0, 0, -1]));
            if !solid(x, y - 1) {
                quads.push(([[x0, y1, -0.5], [x0, y1, 0.5], [x1, y1, 0.5], [x1, y1, -0.5]], [uc; 4], [0, 1, 0]));
            }
            if !solid(x, y + 1) {
                quads.push(([[x0, y0, 0.5], [x0, y0, -0.5], [x1, y0, -0.5], [x1, y0, 0.5]], [uc; 4], [0, -1, 0]));
            }
            if !solid(x - 1, y) {
                quads.push(([[x0, y1, -0.5], [x0, y0, -0.5], [x0, y0, 0.5], [x0, y1, 0.5]], [uc; 4], [-1, 0, 0]));
            }
            if !solid(x + 1, y) {
                quads.push(([[x1, y1, 0.5], [x1, y0, 0.5], [x1, y0, -0.5], [x1, y1, -0.5]], [uc; 4], [1, 0, 0]));
            }
        }
    }
    quads
}

/// `sprite_mesh.weapon_spec`: the donor weapon model with its mesh replaced by the extruded sprite
pub fn weapon_spec(donor: &Path, png: &Path, im: &Img, tex_name: &str, material: &str, grip: (f64, f64), px: f64) -> Py {
    weapon_spec_ex(donor, png, im, tex_name, material, grip, px, false)
}

pub fn weapon_spec_ex(donor: &Path, png: &Path, im: &Img, tex_name: &str, material: &str, grip: (f64, f64), px: f64, upright: bool) -> Py {
    let r = 1.0 / 2f64.sqrt();
    let mut verts = vec![];
    let mut tris = vec![];
    for (corners, uvs, n) in sprite_quads(im) {
        let base = verts.len() as i64;
        let nn = if upright {
            [Py::Int(n[0]), Py::Int(n[2]), Py::Int(n[1])]
        } else {
            [Py::Float((n[0] - n[1]) as f64 * r), Py::Int(n[2]), Py::Float((n[0] + n[1]) as f64 * r)]
        };
        for (c, uv) in corners.iter().zip(uvs.iter()) {
            let (sx, sy, sz) = (c[0] - grip.0, c[1] - grip.1, c[2]);
            let (x, y, z) = if upright {
                (sx * px, sz * px, sy * px)
            } else {
                ((sx - sy) * r * px, sz * px, (sx + sy) * r * px)
            };
            let mut v: Vec<Py> = vec![py_round(x, 5).into(), py_round(y, 5).into(), py_round(z, 5).into(), uv[0].into(), (1.0 - uv[1]).into()];
            v.extend(nn.iter().cloned());
            v.extend([0.28.into(), 0.28.into(), 0.28.into(), 1.0.into()]);
            verts.push(Py::List(v));
        }
        tris.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    let mut tex = Py::dict();
    tex.set("name", tex_name).set("png", pstr(png)).set("format", "RGBA8");
    let mut mat = Py::dict();
    mat.set("name", material).set("template", Py::Null).set("tex0", tex_name).set("nearest", true).set("alpha_test", 128i64);
    let mut mesh = Py::dict();
    mesh.set("material", material).set("template_mesh", 0i64).set("verts", Py::List(verts)).set("tris", tris);
    let mut spec = Py::dict();
    spec.set("donor", pstr(donor)).set("textures", vec![tex]).set("materials", vec![mat]).set("meshes", vec![mesh]);
    spec
}

// ---------------------------------------------------------------------------------------------- weapon_model

const LETTERS: [&str; 4] = ["a", "b", "c", "d"];

fn table(root: &Path, name: &str, path: &Path) -> R<crate::table::Table> {
    let schemas = crate::table::Schemas::load(root).map_err(Exit::Err)?;
    crate::table::Table::new(&schemas, name, read(path)?).map_err(Exit::Err)
}

fn weapon_codes(root: &Path) -> R<Vec<String>> {
    let t = table(root, "gamecmn/res_model3d.json", &root.join("game_data").join("packs").join("gamecmn").join("res_model3d.bxon"))?;
    let f = t.field("code").map_err(Exit::Err)?.clone();
    (0..t.len()).map(|r| t.read(r, &f).map(|v| v.text()).map_err(Exit::Err)).collect()
}

/// `weapon_model.free`: weapon model files whose (res_model3d row, variant) no item row names
pub fn weapon_free(root: &Path, item_table: &Path) -> R<Py> {
    let it = table(root, "syscmn/item.json", item_table)?;
    let (fm, bm, mv) = (
        it.field("field_model").map_err(Exit::Err)?.clone(),
        it.field("battle_model").map_err(Exit::Err)?.clone(),
        it.field("model_variant").map_err(Exit::Err)?.clone(),
    );
    let mut taken = std::collections::HashSet::new();
    for r in 0..it.len() {
        for f in [&fm, &bm] {
            let v = it.read(r, f).map_err(Exit::Err)?.as_i64();
            if v != 65535 {
                taken.insert((v, it.read(r, &mv).map_err(Exit::Err)?.as_i64()));
            }
        }
    }
    let mod_models = root.join("mod").join("romfs").join("3d").join("model");
    let romfs = root.join("game_data").join("romfs").join("3d").join("model");
    let (mut field, mut battle) = (vec![], vec![]);
    for (row, code) in weapon_codes(root)?.iter().enumerate() {
        if !(code.starts_with("w0") || code.starts_with("w1")) {
            continue;
        }
        for (k, letter) in LETTERS.iter().enumerate() {
            let name = format!("{code}{letter}");
            if taken.contains(&(row as i64, k as i64)) || !romfs.join(format!("{name}.pack")).is_file() {
                continue;
            }
            let mut d = Py::dict();
            d.set("row", row).set("variant", k).set("model", name.as_str()).set("in_mod", mod_models.join(format!("{name}.pack")).is_file());
            if code.starts_with("w0") { field.push(d) } else { battle.push(d) }
        }
    }
    let mut out = Py::dict();
    out.set("field", Py::List(field)).set("battle", Py::List(battle));
    Ok(out)
}

/// `weapon_model.build`: one weapon model from the sprite, staged as `<mod>/romfs/3d/model/<name>.pack`
#[allow(clippy::too_many_arguments)]
fn weapon_build(root: &Path, png: &Path, png_text: &Path, row: usize, variant: usize, mod_text: &Path, mod_dir: &Path, grip: (f64, f64), px: f64, upright: bool) -> R<PathBuf> {
    let codes = weapon_codes(root)?;
    let code = codes.get(row).ok_or_else(|| Exit::Err("list index out of range".into()))?;
    let letter = LETTERS.get(variant).ok_or_else(|| Exit::Err("string index out of range".into()))?;
    let name = format!("{code}{letter}");
    let donor = root.join("game_data").join("packs").join("3d").join("model").join(&name).join(format!("{name}.bch"));
    if !donor.is_file() {
        return Err(Exit::Sys(format!("no model {name} (extract it first)")));
    }
    let info = crate::spica::text::info(&read(&donor)?, false).unwrap_or_default();
    let first = |key: &str| info.lines().find(|l| l.trim().starts_with(key)).and_then(|l| l.split_whitespace().nth(1)).map(str::to_string);
    let tex = first("tex ").unwrap_or_else(|| name.clone());
    let im = open_rgba(png)?;
    let mut spec = weapon_spec_ex(&donor, png_text, &im, &tex, &format!("{name}_import_MT"), grip, px, upright);
    let template = first("mat ").ok_or_else(|| Exit::Err("StopIteration".into()))?;
    if let Some(Py::List(m)) = match &mut spec { Py::Dict(items) => items.iter_mut().find(|(k, _)| k == "materials").map(|(_, v)| v), _ => None } {
        m[0].set("template", template);
    }
    let work = root.join("build").join("weapon_models");
    mkdirs(&work)?;
    let text = json::dumps_compact(&spec, true);
    write_text(&work.join(format!("{name}_spec.json")), &text)?;
    let (bytes, _) = crate::spica::build::build(&abs_spec(root, &text)).map_err(spica_err(""))?;
    let bch = work.join(format!("{name}.bch"));
    write(&bch, &bytes)?;
    let rel = format!("{name}.pack");
    let tgt = mod_dir.join("romfs").join("3d").join("model").join(&rel);
    mkdirs(tgt.parent().unwrap())?;
    let retail = read(&root.join("game_data").join("romfs").join("3d").join("model").join(&rel))?;
    let built = crate::pack::rebuild(&retail, &format!("{name}.bch"), &bytes).map_err(Exit::Err)?;
    write(&tgt, &built)?;
    Ok(mod_text.join("romfs").join("3d").join("model").join(rel))
}

fn rotate_xyz(v: [f64; 3], deg: [f64; 3]) -> [f64; 3] {
    let [mut x, mut y, mut z] = v;
    let (rx, ry, rz) = (deg[0].to_radians(), deg[1].to_radians(), deg[2].to_radians());
    if rx.abs() > 1e-9 {
        let (s, c) = rx.sin_cos();
        let (ny, nz) = (y * c - z * s, y * s + z * c);
        y = ny;
        z = nz;
    }
    if ry.abs() > 1e-9 {
        let (s, c) = ry.sin_cos();
        let (nx, nz) = (x * c + z * s, -x * s + z * c);
        x = nx;
        z = nz;
    }
    if rz.abs() > 1e-9 {
        let (s, c) = rz.sin_cos();
        let (nx, ny) = (x * c - y * s, x * s + y * c);
        x = nx;
        y = ny;
    }
    [x, y, z]
}

/// Build one weapon BCH from a 3D OBJ (+ optional MTL/textures) and stage as `<mod>/romfs/3d/model/<name>.pack`.
#[allow(clippy::too_many_arguments)]
fn weapon_build_obj(
    root: &Path,
    obj_path: &Path,
    row: usize,
    variant: usize,
    mod_text: &Path,
    mod_dir: &Path,
    scale: f64,
    offset: [f64; 3],
    rot_deg: [f64; 3],
    nearest: bool,
    double_sided: bool,
) -> R<PathBuf> {
    let codes = weapon_codes(root)?;
    let code = codes.get(row).ok_or_else(|| Exit::Err("list index out of range".into()))?;
    let letter = LETTERS.get(variant).ok_or_else(|| Exit::Err("string index out of range".into()))?;
    let name = format!("{code}{letter}");
    let donor = root.join("game_data").join("packs").join("3d").join("model").join(&name).join(format!("{name}.bch"));
    if !donor.is_file() {
        return Err(Exit::Sys(format!("no model {name} (extract it first)")));
    }
    let info = crate::spica::text::info(&read(&donor)?, false).unwrap_or_default();
    let first = |key: &str| info.lines().find(|l| l.trim().starts_with(key)).and_then(|l| l.split_whitespace().nth(1)).map(str::to_string);
    let template = first("mat ").ok_or_else(|| Exit::Err("donor weapon has no material".into()))?;

    let o = read_obj(obj_path)?;
    if o.faces.is_empty() {
        return Err(Exit::Sys(format!("{} has no faces", pstr(obj_path))));
    }
    let base_dir = obj_path.parent().unwrap_or_else(|| Path::new("."));
    let mtls = match &o.mtllib {
        Some(m) => read_mtl(&base_dir.join(m))?,
        None => vec![],
    };
    let mut by_mat: Vec<(String, Vec<[Corner; 3]>)> = vec![];
    for (tri, m) in &o.faces {
        match by_mat.iter_mut().find(|(k, _)| k == m) {
            Some((_, v)) => v.push(*tri),
            None => by_mat.push((m.clone(), vec![*tri])),
        }
    }

    let work = root.join("build").join("weapon_models");
    let tex_dir = work.join(format!("{name}_tex"));
    mkdirs(&tex_dir)?;
    let mut textures = vec![];
    let mut materials = vec![];
    let mut meshes = vec![];
    for (mi, (mat_name, tris)) in by_mat.iter().enumerate() {
        let mtl = mtls.iter().find(|(k, _)| k == mat_name).map(|(_, v)| v.clone()).unwrap_or_default();
        let tex_name = format!("{name}_imp_{mi}");
        let mat_id = format!("{name}_imp_MT_{mi}");
        let png_out = tex_dir.join(format!("{tex_name}.png"));
        texture_png(&mtl, base_dir, &png_out)?;

        let mut td = Py::dict();
        td.set("name", tex_name.as_str()).set("png", pstr(&png_out)).set("format", "RGBA8");
        textures.push(td);

        let mut md = Py::dict();
        md.set("name", mat_id.as_str()).set("template", template.as_str()).set("tex0", tex_name.as_str());
        if nearest {
            md.set("nearest", true);
        }
        if double_sided {
            md.set("cull", false);
        }
        if mtl.alpha.is_some_and(|a| a < 0.99) {
            md.set("alpha_test", 128i64);
        }
        materials.push(md);

        let mut vmap: std::collections::HashMap<Corner, i64> = std::collections::HashMap::new();
        let mut verts: Vec<Py> = vec![];
        let mut indices: Vec<i64> = vec![];
        for tri in tris {
            let p0 = at(&o.vs, tri[0].0)?;
            let p1 = at(&o.vs, tri[1].0)?;
            let p2 = at(&o.vs, tri[2].0)?;
            let (e1, e2) = ([p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]], [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]]);
            let mut fnrm = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
            let fl = (fnrm[0] * fnrm[0] + fnrm[1] * fnrm[1] + fnrm[2] * fnrm[2]).sqrt();
            if fl > 1e-9 {
                fnrm = [fnrm[0] / fl, fnrm[1] / fl, fnrm[2] / fl];
            } else {
                fnrm = [0.0, 1.0, 0.0];
            }
            for &c in tri {
                let idx = if let Some(&k) = vmap.get(&c) {
                    k
                } else {
                    let k = verts.len() as i64;
                    vmap.insert(c, k);
                    let raw_p = at(&o.vs, c.0)?;
                    let rp = rotate_xyz(raw_p, rot_deg);
                    let pos = [rp[0] * scale + offset[0], rp[1] * scale + offset[1], rp[2] * scale + offset[2]];
                    let uv = if c.1 >= 0 { at(&o.vts, c.1)? } else { [0.5, 0.5] };
                    let raw_n = if c.2 >= 0 { at(&o.vns, c.2)? } else { fnrm };
                    let mut rn = rotate_xyz(raw_n, rot_deg);
                    let nl = (rn[0] * rn[0] + rn[1] * rn[1] + rn[2] * rn[2]).sqrt();
                    if nl > 1e-9 {
                        rn = [rn[0] / nl, rn[1] / nl, rn[2] / nl];
                    } else {
                        rn = [0.0, 1.0, 0.0];
                    }
                    let vc = at(&o.cols, c.0)?.unwrap_or([1.0, 1.0, 1.0]);
                    verts.push(Py::List(vec![
                        py_round(pos[0], 5).into(),
                        py_round(pos[1], 5).into(),
                        py_round(pos[2], 5).into(),
                        py_round(uv[0], 5).into(),
                        py_round(uv[1], 5).into(),
                        py_round(rn[0], 5).into(),
                        py_round(rn[1], 5).into(),
                        py_round(rn[2], 5).into(),
                        py_round(vc[0] * 0.28, 4).into(),
                        py_round(vc[1] * 0.28, 4).into(),
                        py_round(vc[2] * 0.28, 4).into(),
                        1.0.into(),
                    ]));
                    k
                };
                indices.push(idx);
            }
        }
        let mut mesh = Py::dict();
        mesh.set("material", mat_id.as_str()).set("template_mesh", 0i64).set("verts", Py::List(verts)).set("tris", indices);
        meshes.push(mesh);
    }

    let mut spec = Py::dict();
    spec.set("donor", pstr(&donor))
        .set("textures", Py::List(textures))
        .set("materials", Py::List(materials))
        .set("meshes", Py::List(meshes));
    let text = json::dumps_compact(&spec, true);
    write_text(&work.join(format!("{name}_spec.json")), &text)?;
    let (bytes, _) = crate::spica::build::build(&abs_spec(root, &text)).map_err(spica_err(""))?;
    let bch = work.join(format!("{name}.bch"));
    write(&bch, &bytes)?;
    let rel = format!("{name}.pack");
    let tgt = mod_dir.join("romfs").join("3d").join("model").join(&rel);
    mkdirs(tgt.parent().unwrap())?;
    let retail = read(&root.join("game_data").join("romfs").join("3d").join("model").join(&rel))?;
    let built = crate::pack::rebuild(&retail, &format!("{name}.bch"), &bytes).map_err(Exit::Err)?;
    write(&tgt, &built)?;
    Ok(mod_text.join("romfs").join("3d").join("model").join(rel))
}

/// The spec text with relative `donor` / `png` paths made absolute: BchBuild opens them from the project root,
/// the tools' working directory; the Rust builder opens them from this process's directory.
pub fn abs_spec(root: &Path, text: &str) -> String {
    let Ok(mut v) = json::loads(text) else { return text.to_string() };
    let fix = |p: &mut Py| {
        if let Py::Str(s) = p
            && !Path::new(s.as_str()).is_absolute() {
                *s = pstr(&root.join(s.as_str()));
            }
    };
    if let Py::Dict(items) = &mut v {
        for (k, val) in items.iter_mut() {
            if k == "donor" {
                fix(val);
            }
            if k == "textures"
                && let Py::List(ts) = val {
                    for t in ts {
                        if let Py::Dict(ti) = t {
                            for (tk, tv) in ti.iter_mut() {
                                if tk == "png" {
                                    fix(tv);
                                }
                            }
                        }
                    }
                }
        }
    }
    json::dumps_compact(&v, true)
}

/// `python -m tools.weapon_model free [--table T] | sprite PNG --field R:V --battle R:V [--grip X,Y] [--px F] [--orient diagonal|vertical] [--mod DIR] | obj OBJ --field R:V --battle R:V [--scale F] [--offset X,Y,Z] [--rot RX,RY,RZ] [--nearest] [--double-sided] [--mod DIR]`
pub fn cmd_weapon_model(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(
        args,
        &[
            ("--table", 1),
            ("--field", 1),
            ("--battle", 1),
            ("--grip", 1),
            ("--px", 1),
            ("--orient", 1),
            ("--scale", 1),
            ("--offset", 1),
            ("--rot", 1),
            ("--mod", 1),
        ],
        &["--nearest", "--double-sided"],
    )?;
    let cmd = a.choice(0, "cmd", &["free", "sprite", "obj"])?;
    if cmd == "free" {
        let edited = root.join("build").join("table_edits").join("syscmn").join("item.bxon");
        let t = a.path(root, "--table").unwrap_or(if edited.is_file() { edited } else { root.join("game_data").join("packs").join("syscmn").join("item.bxon") });
        return Ok(json::dumps_compact(&weapon_free(root, &t)?, true) + "\n");
    }
    let src_text = a.pos.get(1).ok_or_else(|| Exit::Usage("the following arguments are required: source, --field, --battle".into()))?;
    let (Some(field), Some(battle)) = (a.opt("--field"), a.opt("--battle")) else {
        let missing: Vec<&str> = ["--field", "--battle"].into_iter().filter(|k| a.opt(k).is_none()).collect();
        return Err(Exit::Usage(format!("the following arguments are required: {}", missing.join(", "))));
    };
    let (mod_text, mod_dir) = match a.opt("--mod") {
        Some(m) => path_arg(root, m),
        None => (root.join("mod"), root.join("mod")),
    };
    let rv = |s: &str| -> R<(usize, usize)> {
        let p: Vec<&str> = s.split(':').collect();
        let n = |t: &str| crate::level_tools::py_int(t).ok_or_else(|| Exit::Err(format!("invalid literal for int() with base 10: {}", pyrepr::str_repr(t))));
        if p.len() != 2 {
            return Err(Exit::Err(format!("{} values to unpack (expected 2)", if p.len() < 2 { "not enough" } else { "too many" })));
        }
        Ok((n(p[0])? as usize, n(p[1])? as usize))
    };
    let mut out = String::new();
    if cmd == "obj" {
        let scale = a.float("--scale")?.unwrap_or(1.0);
        let parse3 = |raw: Option<&str>| -> R<[f64; 3]> {
            let Some(s) = raw else { return Ok([0.0, 0.0, 0.0]) };
            let v: Vec<f64> = s.split(',').map(|t| pf(t.trim())).collect::<R<_>>()?;
            if v.len() < 3 {
                return Err(Exit::Err("expected 3 comma-separated floats".into()));
            }
            Ok([v[0], v[1], v[2]])
        };
        let offset = parse3(a.opt("--offset"))?;
        let rot_deg = parse3(a.opt("--rot"))?;
        let nearest = a.flag("--nearest");
        let double_sided = a.flag("--double-sided");
        let (_, obj_path) = path_arg(root, src_text);
        for spec in [field, battle] {
            let (row, var) = rv(spec)?;
            out += &format!(
                "wrote {}\n",
                pstr(&weapon_build_obj(root, &obj_path, row, var, &mod_text, &mod_dir, scale, offset, rot_deg, nearest, double_sided)?)
            );
        }
    } else {
        let px = a.float("--px")?.unwrap_or(0.06);
        let upright = matches!(a.opt("--orient"), Some("vertical" | "upright"));
        let g: Vec<f64> = a.opt("--grip").unwrap_or("3,3").split(',').map(|v| py_float(v).ok_or_else(|| Exit::Err(format!("could not convert string to float: {}", pyrepr::str_repr(v))))).collect::<R<_>>()?;
        if g.len() < 2 {
            return Err(Exit::Err("tuple index out of range".into()));
        }
        let (png_t, png) = path_arg(root, src_text);
        for spec in [field, battle] {
            let (row, var) = rv(spec)?;
            out += &format!("wrote {}\n", pstr(&weapon_build(root, &png, &png_t, row, var, &mod_text, &mod_dir, (g[0], g[1]), px, upright)?));
        }
    }
    let mut res = Py::dict();
    res.set("field_model", rv(field)?.0).set("battle_model", rv(battle)?.0).set("model_variant", rv(field)?.1);
    Ok(out + &json::dumps_compact(&res, true) + "\n")
}

// ---------------------------------------------------------------------------------------------- level_model

const TEMPLATE_MAT: &str = "ya_b002_floor_01";
const TEMPLATE_MESH: i64 = 17;
const TEMPLATE_NODE: i64 = 28;

#[derive(Default, Clone)]
struct Mtl {
    map: Option<String>,
    kd: Option<Vec<f64>>,
    alpha: Option<f64>,
}

fn pf(t: &str) -> R<f64> {
    py_float(t).ok_or_else(|| Exit::Err(format!("could not convert string to float: {}", pyrepr::str_repr(t))))
}

fn read_text_replace(p: &Path) -> R<String> {
    Ok(String::from_utf8_lossy(&read(p)?).into_owned())
}

/// `str.splitlines()` (the line breaks OBJ / MTL files use)
fn lines(t: &str) -> Vec<&str> {
    t.split(['\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}'])
        .collect::<Vec<_>>()
        .into_iter()
        .collect()
}

fn read_mtl(path: &Path) -> R<Vec<(String, Mtl)>> {
    let mut mats: Vec<(String, Mtl)> = vec![];
    if !path.is_file() {
        return Ok(mats);
    }
    let text = read_text_replace(path)?;
    let mut cur: Option<usize> = None;
    for line in text.lines() {
        let s = line.trim();
        let mut it = s.splitn(2, char::is_whitespace);
        let Some(key) = it.next().filter(|k| !k.is_empty()) else { continue };
        let rest = it.next().unwrap_or("").trim_start();
        let rest_words: Vec<&str> = rest.split_whitespace().collect();
        match key {
            "newmtl" => {
                let n = rest.trim().to_string();
                cur = Some(match mats.iter().position(|(k, _)| *k == n) {
                    Some(i) => i,
                    None => {
                        mats.push((n, Mtl::default()));
                        mats.len() - 1
                    }
                });
            }
            "map_Kd" if cur.is_some() => {
                mats[cur.unwrap()].1.map = Some(rest_words.last().ok_or_else(|| Exit::Err("list index out of range".into()))?.to_string())
            }
            "Kd" if cur.is_some() => mats[cur.unwrap()].1.kd = Some(rest_words.iter().take(3).map(|v| pf(v)).collect::<R<_>>()?),
            "d" | "Tr" if cur.is_some() => {
                let v = pf(rest_words.first().ok_or_else(|| Exit::Err("list index out of range".into()))?)?;
                mats[cur.unwrap()].1.alpha = Some(if key == "d" { v } else { 1.0 - v });
            }
            _ => {}
        }
    }
    Ok(mats)
}

type Corner = (i64, i64, i64);

struct Obj {
    vs: Vec<[f64; 3]>,
    cols: Vec<Option<[f64; 3]>>,
    vts: Vec<[f64; 2]>,
    vns: Vec<[f64; 3]>,
    faces: Vec<([Corner; 3], String)>,
    mtllib: Option<String>,
}

fn tuple3(p: &[&str]) -> R<[f64; 3]> {
    if p.len() < 3 {
        return Err(Exit::Err("not enough values".into()));
    }
    Ok([pf(p[0])?, pf(p[1])?, pf(p[2])?])
}

fn read_obj(path: &Path) -> R<Obj> {
    let text = read_text_replace(path)?;
    let mut o = Obj { vs: vec![], cols: vec![], vts: vec![], vns: vec![], faces: vec![], mtllib: None };
    let mut mat = "default".to_string();
    for line in lines(&text) {
        let p: Vec<&str> = line.split_whitespace().collect();
        if p.is_empty() {
            continue;
        }
        match p[0] {
            "v" => {
                o.vs.push(tuple3(&p[1..p.len().min(4)])?);
                o.cols.push(if p.len() >= 7 { Some(tuple3(&p[4..7])?) } else { None });
            }
            "vt" => o.vts.push([pf(p.get(1).ok_or_else(|| Exit::Err("list index out of range".into()))?)?, if p.len() > 2 { pf(p[2])? } else { 0.0 }]),
            "vn" => o.vns.push(tuple3(&p[1..p.len().min(4)])?),
            "usemtl" => mat = p.get(1).map(|s| s.to_string()).unwrap_or_else(|| "default".into()),
            "mtllib" => o.mtllib = Some(p[1..].join(" ")),
            "f" => {
                let mut corners = vec![];
                for tok in &p[1..] {
                    let a: Vec<&str> = tok.split('/').collect();
                    let ix = |t: &str, n: usize| -> R<i64> {
                        if t.is_empty() {
                            return Ok(-1);
                        }
                        let i = crate::level_tools::py_int(t).ok_or_else(|| Exit::Err(format!("invalid literal for int() with base 10: {}", pyrepr::str_repr(t))))?;
                        Ok(if i > 0 { i - 1 } else { n as i64 + i })
                    };
                    corners.push((ix(a[0], o.vs.len())?, ix(a.get(1).copied().unwrap_or(""), o.vts.len())?, ix(a.get(2).copied().unwrap_or(""), o.vns.len())?));
                }
                for k in 1..corners.len().saturating_sub(1) {
                    o.faces.push(([corners[0], corners[k], corners[k + 1]], mat.clone()));
                }
            }
            _ => {}
        }
    }
    Ok(o)
}

/// Python list indexing (negative from the end)
fn at<T: Clone>(v: &[T], i: i64) -> R<T> {
    let j = if i < 0 { i + v.len() as i64 } else { i };
    if j < 0 || j >= v.len() as i64 {
        return Err(Exit::Err("list index out of range".into()));
    }
    Ok(v[j as usize].clone())
}

fn pow2(n: usize) -> usize {
    let mut p = 8;
    while p < n && p < 512 {
        p *= 2;
    }
    p
}

fn texture_png(mat: &Mtl, base: &Path, out: &Path) -> R<()> {
    let src = mat.map.as_ref().map(|m| base.join(m));
    let img = match src {
        Some(s) if s.is_file() => open_rgba(&s)?,
        _ => {
            let kd = mat.kd.clone().unwrap_or(vec![0.8, 0.8, 0.8]);
            let c: Vec<u8> = kd.iter().map(|&c| (c.min(1.0).max(0.0) * 255.0) as i64 as u8).chain([255]).collect();
            if c.len() != 4 {
                return Err(Exit::Err("color must be int or tuple".into()));
            }
            Img::new(8, 8, 4, &c)
        }
    };
    let (w, h) = (pow2(img.w), pow2(img.h));
    let img = if (w, h) != (img.w, img.h) {
        if img.w.max(img.h) <= 64 { pil::resize_nearest(&img, w, h) } else { pil::resize_lanczos(&img, w, h) }
    } else {
        img
    };
    save_png(out, &img)
}

fn pmin(it: impl IntoIterator<Item = f64>) -> f64 {
    let mut it = it.into_iter();
    let mut m = it.next().unwrap_or(f64::NAN);
    for x in it {
        if x < m {
            m = x;
        }
    }
    m
}
fn pmax(it: impl IntoIterator<Item = f64>) -> f64 {
    let mut it = it.into_iter();
    let mut m = it.next().unwrap_or(f64::NAN);
    for x in it {
        if x > m {
            m = x;
        }
    }
    m
}

#[derive(Clone, Debug)]
struct LevelBuildOpts {
    scale: f64,
    ceiling: f64,
    append_donor: Option<PathBuf>,
    unlit: bool,
    double_sided: bool,
    nearest: bool,
    alpha_test: i64,
}

impl Default for LevelBuildOpts {
    fn default() -> Self {
        Self {
            scale: 1.0,
            ceiling: 4.0,
            append_donor: None,
            unlit: false,
            double_sided: false,
            nearest: true,
            alpha_test: 128,
        }
    }
}

fn inspect_static_donor(bch: &[u8]) -> R<(String, i64, i64, usize)> {
    let info = crate::spica::text::info(bch, false).map_err(Exit::Err)?;
    let mut mats: Vec<(String, bool)> = vec![];
    let mut first_mesh: Option<(i64, usize, i64)> = None;
    let mut plain_mesh: Option<(i64, usize, i64)> = None;
    for l in info.lines() {
        let t = l.trim();
        if t.starts_with("mat ") {
            if let Some(name) = t.split_whitespace().nth(1) {
                mats.push((name.to_string(), t.contains("-ss-")));
            }
        } else if t.starts_with("mesh ") && !t.contains(" skin Smooth ") {
            let mi = t.split_whitespace().nth(1).and_then(crate::level_tools::py_int);
            let m = t.split(" mat ").nth(1).and_then(|r| r.split_whitespace().next()).and_then(crate::level_tools::py_int);
            let n = t.split(" node ").nth(1).and_then(|r| r.split_whitespace().next()).and_then(crate::level_tools::py_int);
            if let (Some(mi), Some(m), Some(n)) = (mi, m, n) {
                let m = m as usize;
                if first_mesh.is_none() {
                    first_mesh = Some((mi, m, n));
                }
                if plain_mesh.is_none() && mats.get(m).is_some_and(|(_, ss)| !*ss) {
                    plain_mesh = Some((mi, m, n));
                }
            }
        }
    }
    let (mi, m_idx, node) = plain_mesh.or(first_mesh).ok_or_else(|| Exit::Err("donor level BCH has no static mesh".into()))?;
    let mat_name = mats
        .get(m_idx)
        .map(|(n, _)| n.clone())
        .ok_or_else(|| Exit::Err("donor level BCH has no template material".into()))?;
    Ok((mat_name, mi, node, mats.len()))
}

/// `level_model.build`: the .bch, the scaled OBJ and the summary dict
fn level_build(root: &Path, obj_text: &Path, out_text: &Path, opts: &LevelBuildOpts) -> R<Py> {
    let scale = opts.scale;
    let ceiling = opts.ceiling;
    let obj = abs(root, &obj_text.to_string_lossy());
    let out = abs(root, &out_text.to_string_lossy());
    let o = read_obj(&obj)?;
    if o.faces.is_empty() {
        return Err(Exit::Sys("the OBJ has no faces".into()));
    }
    let obj_dir = obj.parent().unwrap_or(Path::new("")).to_path_buf();
    let mats = match &o.mtllib { Some(m) => read_mtl(&obj_dir.join(m))?, None => vec![] };
    let mat_of = |n: &str| mats.iter().find(|(k, _)| k == n).map(|(_, m)| m.clone()).unwrap_or_default();
    mkdirs(out.parent().unwrap())?;
    let work_name = format!("{}_work", out.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
    let work = out.parent().unwrap().join(&work_name);
    let work_text = out_text.parent().unwrap_or(Path::new("")).join(&work_name);
    mkdirs(&work)?;
    let p: Vec<[f64; 3]> = o.vs.iter().map(|v| [v[0] * scale, v[1] * scale, v[2] * scale]).collect();
    let normal = |t: &[Corner; 3]| -> R<[f64; 3]> {
        let (a, b, c) = (at(&p, t[0].0)?, at(&p, t[1].0)?, at(&p, t[2].0)?);
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let ln = py_sum(n.iter().map(|x| x * x)).sqrt();
        let ln = if ln == 0.0 { 1.0 } else { ln };
        Ok([n[0] / ln, n[1] / ln, n[2] / ln])
    };
    let min_y = |t: &[Corner; 3]| -> R<f64> { Ok(pmin([at(&p, t[0].0)?[1], at(&p, t[1].0)?[1], at(&p, t[2].0)?[1]])) };
    let mut floor_ys = vec![];
    let mut ceilings = 0usize;
    for (t, _) in &o.faces {
        let n = normal(t)?;
        if n[1] > 0.7 {
            floor_ys.push(min_y(t)?);
        }
        if n[1] < -0.7 {
            ceilings += 1;
        }
    }
    let floor = if floor_ys.is_empty() { pmin(p.iter().map(|v| v[1])) } else { pmin(floor_ys.iter().copied()) };
    let mut high = 0usize;
    for (t, _) in &o.faces {
        if min_y(t)? > floor + ceiling {
            high += 1;
        }
    }
    // groups in first-use order, then sorted by material name
    let mut groups: Vec<(String, Vec<Py>, Vec<i64>)> = vec![];
    for (t, mat) in &o.faces {
        let gi = match groups.iter().position(|(m, _, _)| m == mat) {
            Some(i) => i,
            None => {
                groups.push((mat.clone(), vec![], vec![]));
                groups.len() - 1
            }
        };
        let n = normal(t)?;
        for &(v, vt, vn) in t {
            let uv = if 0 <= vt && (vt as usize) < o.vts.len() { o.vts[vt as usize] } else { [0.0, 0.0] };
            let nn = if 0 <= vn && (vn as usize) < o.vns.len() { o.vns[vn as usize] } else { n };
            let c = at(&o.cols, v)?.unwrap_or([0.5, 0.5, 0.5]);
            let q = at(&p, v)?;
            let g = &mut groups[gi];
            g.2.push(g.1.len() as i64);
            g.1.push(Py::List(vec![
                py_round(q[0], 4).into(), py_round(q[1], 4).into(), py_round(q[2], 4).into(), py_round(uv[0], 5).into(),
                py_round(1.0 - uv[1], 5).into(), nn[0].into(), nn[1].into(), nn[2].into(), c[0].into(), c[1].into(), c[2].into(), 1.0.into(),
            ]));
        }
    }
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    let (donor, tpl_mat, tpl_mesh, tpl_node, append_mode, prefix_idx) = if let Some(ref ap) = opts.append_donor {
        let dbytes = read(ap)?;
        let (tm, tmi, tn, n_existing) = inspect_static_donor(&dbytes)?;
        (ap.clone(), tm, tmi, tn, true, n_existing)
    } else {
        let d = root.join("game_data").join("packs").join("3d").join("bg").join("b002_101a").join("b002_101a.bch");
        (d, TEMPLATE_MAT.to_string(), TEMPLATE_MESH, TEMPLATE_NODE, false, 0)
    };
    let (mut textures, mut materials, mut meshes) = (vec![], vec![], vec![]);
    for (k, (mat, verts, tris)) in groups.iter().enumerate() {
        let name = if append_mode {
            format!("add_{:02}_{k:02}", prefix_idx)
        } else {
            format!("lm_{k:02}")
        };
        let png = work.join(format!("{name}.png"));
        let m = mat_of(mat);
        texture_png(&m, &obj_dir, &png)?;
        let cut = m.alpha.unwrap_or(1.0) < 1.0;
        let mut t = Py::dict();
        t.set("name", name.as_str()).set("png", pstr(&work_text.join(format!("{name}.png")))).set("format", "RGBA8");
        textures.push(t);
        let mut md = Py::dict();
        md.set("name", name.as_str()).set("template", tpl_mat.as_str()).set("tex0", name.as_str()).set("wrap", "repeat");
        if opts.nearest {
            md.set("nearest", true);
        }
        if opts.unlit {
            md.set("unlit", true);
        }
        if cut {
            md.set("alpha_test", opts.alpha_test).set("cull", "none");
        } else if opts.double_sided {
            md.set("cull", "none");
        }
        materials.push(md);
        for chunk in tris.chunks(60000) {
            let mut used: Vec<i64> = chunk.to_vec();
            used.sort();
            used.dedup();
            let remap: std::collections::HashMap<i64, i64> = used.iter().enumerate().map(|(i, &o)| (o, i as i64)).collect();
            let mut me = Py::dict();
            me.set("material", name.as_str())
                .set("template_mesh", tpl_mesh)
                .set("node", tpl_node)
                .set("layer", if cut { 1i64 } else { 0 })
                .set("verts", Py::List(used.iter().map(|&i| verts[i as usize].clone()).collect()))
                .set("tris", chunk.iter().map(|i| remap[i]).collect::<Vec<i64>>());
            meshes.push(me);
        }
    }
    let n_meshes = meshes.len();
    let mut spec = Py::dict();
    spec.set("donor", pstr(&donor));
    if append_mode {
        spec.set("keep_textures", true)
            .set("keep_materials", true)
            .set("keep_meshes", true)
            .set("append_meshes", true);
    } else {
        spec.set("clear_other_models", true);
    }
    spec.set("textures", Py::List(textures)).set("materials", Py::List(materials)).set("meshes", Py::List(meshes));
    let text = json::dumps_compact(&spec, true);
    write(&work.join("bg_spec.json"), text.as_bytes())?;
    let bch_text = out_text.with_extension("bch");
    let bch = out.with_extension("bch");
    let (bytes, _) = crate::spica::build::build(&abs_spec(root, &text))
        .map_err(|e| Exit::Sys(format!("BchBuild failed: [{}]", pyrepr::str_repr(e.lines().last().unwrap_or("")))))?;
    write(&bch, &bytes)?;
    let scaled_text = out_text.with_extension("scaled.obj");
    let scaled = out.with_extension("scaled.obj");
    let mut lines_out: Vec<String> = p.iter().map(|q| format!("v {} {} {}", pyrepr::fixed(q[0], 4), pyrepr::fixed(q[1], 4), pyrepr::fixed(q[2], 4))).collect();
    lines_out.extend(o.faces.iter().map(|(t, _)| format!("f {}", t.iter().map(|c| (c.0 + 1).to_string()).collect::<Vec<_>>().join(" "))));
    write_text(&scaled, &(lines_out.join("\n") + "\n"))?;
    let lo: Vec<f64> = (0..3).map(|i| pmin(p.iter().map(|q| q[i]))).collect();
    let hi: Vec<f64> = (0..3).map(|i| pmax(p.iter().map(|q| q[i]))).collect();
    let mut warnings: Vec<Py> = vec![];
    if ceilings > 0 || high > 0 {
        warnings.push(
            format!(
                "{ceilings} downward faces and {high} faces more than {} units above the floor: the high dungeon camera would show them over the hero (leave the room open at the top)",
                pyrepr::float_repr(ceiling)
            )
            .into(),
        );
    }
    if hi[1] - lo[1] < 0.5 && (hi[0] - lo[0]).max(hi[2] - lo[2]) < 3.0 {
        warnings.push("the model is very small: check --scale (1.7 units = adult height)".into());
    }
    let mut res = Py::dict();
    res.set("bch", pstr(&bch_text))
        .set("scaled_obj", pstr(&scaled_text))
        .set("materials", groups.len())
        .set("meshes", n_meshes)
        .set("triangles", o.faces.len())
        .set("bounds", Py::List(vec![lo.into(), hi.into()]))
        .set("floor", floor)
        .set("warnings", Py::List(warnings));
    Ok(res)
}

fn staged_py(st: crate::modfs::Staged, replacement: &Path) -> Py {
    let mut d = Py::dict();
    d.set("pack", st.pack)
        .set("member", st.member)
        .set("replacement", pstr(replacement))
        .set("mod_file", pstr(&st.mod_file))
        .set("size", st.size)
        .set("original_size", st.original_size)
        .set("sha256", st.sha256);
    d
}

fn install_level(root: &Path, obj: &Path, out: &Path, level: &str, mod_text: &Path, mod_dir: &Path, opts: &LevelBuildOpts, collision: bool, append: bool) -> R<Py> {
    let bg = crate::level_write::bg_name(root, level);
    let mut build_opts = opts.clone();
    if append {
        let mod_pack = mod_dir.join("romfs").join("3d").join("bg").join(format!("{bg}.pack"));
        let donor_path = if mod_pack.is_file()
            && let Ok(pbytes) = std::fs::read(&mod_pack)
            && let Ok(pk) = crate::pack::Pack::parse(&pbytes)
            && let Some(e) = pk.entries.iter().find(|e| e.name.eq_ignore_ascii_case(&format!("{bg}.bch")))
        {
            let tmp = abs(root, &out.to_string_lossy()).with_extension("append_donor.bch");
            mkdirs(tmp.parent().unwrap())?;
            write(&tmp, pk.data(e))?;
            tmp
        } else {
            root.join("game_data").join("packs").join("3d").join("bg").join(&bg).join(format!("{bg}.bch"))
        };
        build_opts.append_donor = Some(donor_path);
    }
    let mut res = level_build(root, obj, out, &build_opts)?;
    let bch_text = PathBuf::from(match res.get("bch") { Some(Py::Str(s)) => s.clone(), _ => String::new() });
    let bch = abs(root, &bch_text.to_string_lossy());
    let bytes = read(&bch)?;
    let st = crate::modfs::stage_member(root, &format!("3d/bg/{bg}.pack"), &format!("{bg}.bch"), &bytes, mod_dir, Some(&root.join("build").join("staged")))
        .map_err(Exit::Err)?;
    let mut st = staged_py(st, &bch_text);
    // mod_file as Python prints it: from the --mod text
    st.set("mod_file", pstr(&mod_text.join("romfs").join("3d").join("bg").join(format!("{bg}.pack"))));
    res.set("bg", bg.as_str()).set("appended", append);
    res.set("staged", st);
    let preview = root.join("build").join("level_model").join(level).join("preview");
    if preview.exists() {
        std::fs::remove_dir_all(&preview).map_err(|e| Exit::Err(os_error(&e, &preview)))?;
    }
    mkdirs(&preview)?;
    let parser = crate::bch::BchParser::new(&bytes, None).map_err(Exit::Err)?;
    for (name, img) in parser.extract_textures().map_err(Exit::Err)? {
        crate::png_out::write_rgba(&preview.join(format!("{name}.png")), img.w as u32, img.h as u32, &img.rgba, &[]).map_err(Exit::Err)?;
    }
    let preview_obj = preview.join(format!("{level}.obj"));
    match parser.parse_model("", &crate::bch::Maps::default()).map_err(Exit::Err)? {
        Some(model) => {
            let (obj_txt, mtl_txt) = crate::model_export::export_obj(&model).map_err(Exit::Err)?;
            write_text(&preview_obj, &obj_txt)?;
            write_text(&preview.join(format!("{level}.mtl")), &mtl_txt)?;
            // the glTF beside it (Open 3D map in Blender prefers it); a failure only loses that preview
            let _ = crate::model_export::write_model(&model, &preview, level);
        }
        None => {
            let scaled = match res.get("scaled_obj") { Some(Py::Str(s)) => abs(root, s), _ => PathBuf::new() };
            copy(&scaled, &preview_obj)?;
        }
    }
    res.set("preview_obj", pstr(&preview_obj));
    if collision {
        let scaled = match res.get("scaled_obj") { Some(Py::Str(s)) => s.clone(), _ => String::new() };
        let r = crate::tools::run(root, "collision_gen", &[level.to_string(), "--obj".into(), scaled, "--stage".into(), pstr(mod_text)], None);
        res.set("collision_ok", r.code == 0);
        if r.code != 0 {
            let t = if r.stderr.trim().is_empty() { r.stdout.trim() } else { r.stderr.trim() };
            let last = t.lines().last().map(|l| format!("[{}]", pyrepr::str_repr(l))).unwrap_or_else(|| "[]".into());
            if let Some(Py::List(w)) = match &mut res { Py::Dict(items) => items.iter_mut().find(|(k, _)| k == "warnings").map(|(_, v)| v), _ => None } {
                w.push(format!("collision rebuild failed: {last}").into());
            }
        }
    }
    Ok(res)
}

fn reset_level(root: &Path, level: &str, mod_dir: &Path) -> R<Py> {
    let preview = root.join("build").join("level_model").join(level).join("preview");
    if preview.exists() {
        std::fs::remove_dir_all(&preview).map_err(|e| Exit::Err(os_error(&e, &preview)))?;
    }
    let bg = crate::level_write::bg_name(root, level);
    let retail = root.join("game_data").join("packs").join("3d").join("bg").join(&bg).join(format!("{bg}.bch"));
    let staged = mod_dir.join("romfs").join("3d").join("bg").join(format!("{bg}.pack"));
    if staged.is_file() && retail.is_file() {
        crate::modfs::stage_member(root, &format!("3d/bg/{bg}.pack"), &format!("{bg}.bch"), &read(&retail)?, mod_dir, Some(&root.join("build").join("staged")))
            .map_err(Exit::Err)?;
    }
    let mut d = Py::dict();
    d.set("reset", true).set("level", level).set("bg", bg.as_str());
    Ok(d)
}

/// `python -m tools.level_model [OBJ OUT] [--scale F] [--ceiling F] [--install-level ID] [--mod DIR] [--collision] [--append] [--unlit] [--double-sided] [--linear] [--alpha-test N] [--reset-level ID]`
pub fn cmd_level_model(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(
        args,
        &[("--scale", 1), ("--ceiling", 1), ("--install-level", 1), ("--mod", 1), ("--reset-level", 1), ("--alpha-test", 1)],
        &["--collision", "--append", "--unlit", "--double-sided", "--linear"],
    )?;
    if a.pos.len() > 2 {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[2..].join(" "))));
    }
    let (mod_text, mod_dir) = match a.opt("--mod") {
        Some(m) => path_arg(root, m),
        None => (root.join("mod"), root.join("mod")),
    };
    let opts = LevelBuildOpts {
        scale: a.float("--scale")?.unwrap_or(1.0),
        ceiling: a.float("--ceiling")?.unwrap_or(4.0),
        append_donor: None,
        unlit: a.flag("--unlit"),
        double_sided: a.flag("--double-sided"),
        nearest: !a.flag("--linear"),
        alpha_test: a.int("--alpha-test")?.unwrap_or(128).clamp(0, 255),
    };
    if let Some(level) = a.opt("--reset-level").filter(|s| !s.is_empty()) {
        return Ok(json::dumps_compact(&reset_level(root, level, &mod_dir)?, true) + "\n");
    }
    let (Some(obj), Some(out)) = (a.pos.first(), a.pos.get(1)) else {
        return Err(Exit::Usage("obj and out are required unless --reset-level is used".into()));
    };
    let (obj, out) = (PathBuf::from(obj), PathBuf::from(out));
    let res = match a.opt("--install-level").filter(|s| !s.is_empty()) {
        Some(level) => install_level(root, &obj, &out, level, &mod_text, &mod_dir, &opts, a.flag("--collision"), a.flag("--append"))?,
        None => level_build(root, &obj, &out, &opts)?,
    };
    Ok(json::dumps_compact(&res, true) + "\n")
}
