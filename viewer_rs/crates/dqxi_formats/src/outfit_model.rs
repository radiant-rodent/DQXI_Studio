//! A character model edited in Blender, back into the game's model. Parts that did not change keep the game's own
//! mesh; changed and new ones are built again with the game's material, outline and bones. The far model gets the
//! same parts.

use super::*;
use crate::rig;

/// What [`import`] did, for the user.
#[derive(Default, Debug, PartialEq)]
pub struct Report {
    pub changed: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub notes: Vec<String>,
}

pub struct Imported {
    /// the model per donor, in the same order
    pub models: Vec<Vec<u8>>,
    /// pictures of the game's materials that are different in the .glb: texture name, width, height, RGBA
    pub pictures: Vec<(String, usize, usize, Vec<u8>)>,
    pub report: Report,
}

fn text(e: Exit) -> String {
    match e {
        Exit::Err(m) | Exit::Sys(m) | Exit::Usage(m) => m,
        #[allow(unreachable_patterns)]
        _ => "the model could not be read".into(),
    }
}

/// "Body_MS.001" -> "Body_MS"
fn plain(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((a, n)) if n.len() == 3 && n.bytes().all(|c| c.is_ascii_digit()) => a,
        _ => name,
    }
}

/// "L_Hand02_MS" -> "L_Hand02"
pub fn label(part: &str) -> String {
    plain(part).trim_end_matches("_MS").replace('_', " ")
}

struct Corner {
    p: [f64; 3],
    uv: [f64; 2],
    bones: Vec<(String, f64)>,
}

/// The triangles of a part by their middle.
fn faces(src: &Source, m: &SrcMesh) -> Vec<Corner> {
    m.tris
        .chunks_exact(3)
        .map(|t| {
            let mut c = Corner { p: [0.0; 3], uv: [0.0; 2], bones: vec![] };
            for v in t.iter().map(|&i| &m.verts[i]) {
                (0..3).for_each(|k| c.p[k] += v.p[k] / 3.0);
                (0..2).for_each(|k| c.uv[k] += v.uv[k] / 3.0);
                for (b, w) in [(v.b0, v.w0), (v.b1, v.w1)].into_iter().filter(|x| x.1 > 0.0) {
                    let n = &src.joints[b].name;
                    match c.bones.iter_mut().find(|x| x.0 == *n) {
                        Some(x) => x.1 += w / 3.0,
                        None => c.bones.push((n.clone(), w / 3.0)),
                    }
                }
            }
            c
        })
        .collect()
}

/// The same triangles, pictures and bones, in any order.
fn same(a: &[Corner], b: &[Corner]) -> bool {
    const CELL: f64 = 0.002;
    if a.len() != b.len() {
        return false;
    }
    let cell = |p: &[f64; 3]| p.map(|x| (x / CELL).floor() as i64);
    let mut grid: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
    for (i, c) in b.iter().enumerate() {
        grid.entry(cell(&c.p)).or_default().push(i);
    }
    let mut used = vec![false; b.len()];
    a.iter().all(|c| {
        let at = cell(&c.p);
        let near = (0..27).filter_map(|n| grid.get(&[at[0] + n % 3 - 1, at[1] + n / 3 % 3 - 1, at[2] + n / 9 - 1])).flatten();
        let weight = |x: &Corner, n: &str| x.bones.iter().find(|b| b.0 == n).map_or(0.0, |b| b.1);
        let hit = near.copied().find(|&i| {
            let d = &b[i];
            !used[i]
                && (0..3).all(|k| (c.p[k] - d.p[k]).abs() < 2e-4)
                && (0..2).all(|k| (c.uv[k] - d.uv[k]).abs() < 2e-3)
                && c.bones.iter().chain(&d.bones).all(|(n, _)| (weight(c, n) - weight(d, n)).abs() < 0.12)
        });
        hit.map(|i| used[i] = true).is_some()
    })
}

/// How much bigger `to` is than `from`, by where the bones both have are.
fn scale_to(from: &Source, to: &Source) -> f64 {
    let away = |j: &Joint| norm(&[j.world_mat[0][3], j.world_mat[1][3], j.world_mat[2][3]]);
    let mut all: Vec<f64> = vec![];
    for j in &from.joints {
        if let Some(k) = to.joints.iter().find(|k| k.name == j.name)
            && away(j) > 1e-6
            && away(k) > 1e-6
        {
            all.push(away(k) / away(j));
        }
    }
    // the middle one: a few bones may sit somewhere else
    all.sort_by(f64::total_cmp);
    all.get(all.len() / 2).copied().unwrap_or(1.0)
}

struct DonorMesh {
    name: String,
    material: String,
    smooth: bool,
    /// drawn with more than one set of picture coordinates (faces)
    face: bool,
}

struct DonorInfo {
    meshes: Vec<DonorMesh>,
    bones: Vec<DonorBone>,
    /// material -> texture
    textures: HashMap<String, String>,
    /// for new materials
    template: String,
}

fn donor_info(bch: &[u8]) -> R<DonorInfo> {
    let (g, root) = crate::spica::open(bch).map_err(Exit::Err)?;
    let model = *rig::items(&g, root, "Models").first().ok_or(Exit::Err("no model".into()))?;
    let mats: Vec<(String, String)> = rig::items(&g, model, "Materials").into_iter().map(|m| (rig::s(&g, m, "_Name"), rig::s(&g, m, "Texture0Name"))).collect();
    let bind = rig::bind_world(&rig::bones(&g, model));
    let meshes = rig::meshes(&g, model, &bind)
        .iter()
        .map(|m| DonorMesh {
            name: rig::node_name(&g, model, m.node).unwrap_or_default(),
            material: mats.get(m.material).map(|x| x.0.clone()).unwrap_or_default(),
            smooth: m.subs.iter().all(|s| s.smooth),
            face: m.uv_sets[1],
        })
        .collect();
    let d = parse_donor(bch)?;
    Ok(DonorInfo { meshes, bones: d.bones, textures: mats.into_iter().collect(), template: d.template_mat })
}

/// Builds every model of `donors` (near, far; the first one is what `reference` was exported from) with the parts of
/// `glb`. `reference` is the .glb the Studio wrote. `work` holds the pictures of new materials.
pub fn import(reference: &Path, glb: &Path, donors: &[Vec<u8>], work: &Path) -> Result<Imported, String> {
    run(reference, glb, donors, work).map_err(text)
}

fn run(reference: &Path, glb: &Path, donors: &[Vec<u8>], work: &Path) -> R<Imported> {
    let was = Source::load(reference)?;
    let mut src = Source::load(glb)?;
    // the ball Blender makes to draw bones with
    src.meshes.retain(|m| !m.name.starts_with("Icosphere"));
    let mut rep = Report::default();
    if src.meshes.is_empty() {
        return err("there is no model in this file");
    }
    let known: HashSet<&str> = was.joints.iter().map(|j| j.name.as_str()).collect();
    if !src.joints.iter().any(|j| known.contains(j.name.as_str())) {
        return err("the model is not bound to the character's skeleton. Start from the file \"Open in Blender\" gives you and parent your parts to its armature");
    }
    // Blender drops the size of the root bone (0.96 on the hero), other programs work in centimetres
    let size = scale_to(&src, &was);
    for m in &mut src.meshes {
        m.verts = scale_verts(&m.verts, size);
    }
    // ---- which parts are still the game's
    let old: Vec<Vec<Corner>> = was.meshes.iter().map(|m| faces(&was, m)).collect();
    let mut kept: HashSet<&str> = HashSet::new();
    let mut taken = vec![false; old.len()];
    let mut new: Vec<&SrcMesh> = vec![];
    for m in &src.meshes {
        if m.name.ends_with("_Outline") {
            continue; // made again from the part
        }
        let f = faces(&src, m);
        match (0..old.len()).find(|&i| !taken[i] && was.materials[was.meshes[i].material].name == src.materials[m.material].name && same(&f, &old[i])) {
            Some(i) => {
                taken[i] = true;
                kept.insert(&was.meshes[i].name);
            }
            None => new.push(m),
        }
    }
    let infos: Vec<DonorInfo> = donors.iter().map(|d| donor_info(d)).collect::<R<_>>()?;
    let near = infos.first().ok_or(Exit::Err("no model to build on".into()))?;
    let is_part = |n: &str| near.meshes.iter().any(|m| m.name == n);
    let face_of = |n: &str| near.meshes.iter().any(|m| m.name == n && m.face);
    // hidden hand poses that Blender left out are still needed by the animations
    let hand = |n: &str| n.contains("Hand");
    let mut build: Vec<(&SrcMesh, String)> = vec![];
    for m in new {
        // a part with two materials comes as "<part>_0" and "<part>_1"
        let base = plain(&m.name);
        let base = base.rsplit_once('_').filter(|(a, n)| !is_part(base) && is_part(plain(a)) && n.parse::<u8>().is_ok()).map_or(base, |x| plain(x.0));
        let mat = &src.materials[m.material].name;
        if face_of(base) || near.meshes.iter().any(|d| d.face && d.material == *mat) {
            if let Some(d) = near.meshes.iter().find(|d| d.face && (d.name == base || d.material == *mat)) {
                kept.insert(was.meshes.iter().map(|w| w.name.as_str()).find(|n| *n == d.name).unwrap_or(""));
                rep.notes.push(format!("{} keeps its shape: the game draws faces in a special way. Its picture can be changed.", label(&d.name)));
            }
            continue;
        }
        // new parts by the name of the object: that is what people rename in Blender
        let shown = label(if is_part(base) { base } else { &m.node });
        let list = if is_part(base) { &mut rep.changed } else { &mut rep.added };
        if !list.contains(&shown) {
            list.push(shown.clone());
        }
        if m.verts.iter().all(|v| v.b0 == 0 && v.w1 == 0.0) {
            rep.notes.push(format!("{} is not attached to any bone, so it will not move along. Give it a vertex group with the name of a bone (Head, for example).", shown));
        }
        build.push((m, base.to_string()));
    }
    for (i, m) in was.meshes.iter().enumerate() {
        let n = m.name.as_str();
        if !taken[i] && !kept.contains(n) && !build.iter().any(|b| b.1 == n) {
            if hand(n) {
                kept.insert(n);
            } else {
                rep.removed.push(label(n));
            }
        }
    }
    // ---- pictures
    mkdirs(work)?;
    let mut pictures: Vec<(String, usize, usize, Vec<u8>)> = vec![];
    let mut own: HashMap<usize, PathBuf> = HashMap::new();
    let mut used: Vec<usize> = src.meshes.iter().map(|m| m.material).collect();
    used.sort();
    used.dedup();
    for mi in used {
        let m = &src.materials[mi];
        if let Some(tex) = near.textures.get(&m.name) {
            let before = was.materials.iter().find(|w| w.name == m.name);
            let differs = before.is_some_and(|b| {
                let n = b.image.px.len().max(1);
                (b.image.w, b.image.h) != (m.image.w, m.image.h) || b.image.px.iter().zip(&m.image.px).map(|(a, b)| a.abs_diff(*b) as usize).sum::<usize>() > n
            });
            let face = near.meshes.iter().any(|d| d.face && d.material == m.name);
            if differs && !face && !pictures.iter().any(|p| p.0 == *tex) {
                pictures.push((tex.clone(), m.image.w, m.image.h, m.image.px.clone()));
            }
        } else {
            let p = work.join(format!("own_{mi}.png"));
            crate::png_out::write_rgba(&p, m.image.w as u32, m.image.h as u32, &m.image.px, &[]).map_err(Exit::Err)?;
            own.insert(mi, p);
        }
    }
    // ---- the models
    let mut models = vec![];
    for (n, (bch, info)) in donors.iter().zip(&infos).enumerate() {
        let donor = work.join(format!("donor_{n}.bch"));
        write(&donor, bch)?;
        let by: HashMap<&str, usize> = info.bones.iter().enumerate().map(|(i, b)| (b.name.as_str(), i)).collect();
        let fallback = by.get("Spine02").or(by.get("Hips")).copied().unwrap_or(0);
        let bone = |j: usize| -> usize {
            let mut cur = j as i64;
            while cur >= 0 {
                // the far model has fewer bones: the next one up the source skeleton that it has
                if let Some(&d) = by.get(src.joints[cur as usize].name.as_str()) {
                    return d;
                }
                cur = src.joints[cur as usize].parent;
            }
            fallback
        };
        let resolve = |v: &Vert| -> Resolved {
            let (a, b) = (bone(v.b0), bone(v.b1));
            if a == b { (a, 1.0, a, 0.0) } else { (a, v.w0, b, v.w1) }
        };
        let stem = |s: &str| s.trim_end_matches("_Outline").to_string();
        let keep: Vec<i64> = info.meshes.iter().enumerate().filter(|(_, m)| kept.contains(stem(&m.name).as_str()) || !was.meshes.iter().any(|w| w.name == stem(&m.name))).map(|x| x.0 as i64).collect();
        let first = |outline: bool, material: &str| {
            let ok = |m: &&DonorMesh| m.smooth && !m.face && m.name.ends_with("_Outline") == outline;
            let at = |f: &dyn Fn(&DonorMesh) -> bool| info.meshes.iter().position(|m| ok(&m) && f(m));
            at(&|m| m.material == material).or_else(|| at(&|_| true))
        };
        let mut mats = vec![];
        let mut texs = vec![];
        let mut order: Vec<&usize> = own.keys().collect();
        order.sort();
        for mi in order {
            let m = &src.materials[*mi];
            let mut t = Py::dict();
            t.set("name", format!("own_{mi}")).set("png", pstr(&own[mi])).set("format", "RGBA8");
            texs.push(t);
            let mut d = Py::dict();
            d.set("name", format!("own_MT_{mi}")).set("template", info.template.as_str()).set("tex0", format!("own_{mi}")).set("wrap", "repeat").set("cull", m.cull);
            if let Some(a) = m.alpha_test {
                d.set("alpha_test", a);
            }
            mats.push(d);
        }
        let mut meshes = vec![];
        for (m, part) in &build {
            let name = &src.materials[m.material].name;
            let far = name.replace("high", "low");
            let mat = if own.contains_key(&m.material) { format!("own_MT_{}", m.material) } else { [name, &far].into_iter().find(|n| info.textures.contains_key(*n)).cloned().unwrap_or(info.template.clone()) };
            let node = info.meshes.iter().position(|d| d.name == *part).or_else(|| info.meshes.iter().position(|d| d.name.starts_with("Body"))).unwrap_or(0);
            let grey: Vec<Vert> = m.verts.iter().map(|v| Vert { c: [0.5, 0.5, 0.5, 1.0], ..v.clone() }).collect();
            if grey.len() > 60000 {
                return err(format!("{} has too many points ({}). The game's own bodies have about 1,000", label(part), grey.len()));
            }
            for (verts, tris) in split_for_palette(&grey, &m.tris, &resolve) {
                for outline in [false, true] {
                    let Some(template) = first(outline, &mat) else {
                        if outline { continue } else { return err("the game's model has no part to build on") }
                    };
                    let mut d = Py::dict();
                    d.set("material", mat.as_str()).set("template_mesh", template).set("skin", "smooth").set("vertex_color", true).set("node", node + outline as usize);
                    d.set("verts", Py::List(verts.clone())).set("tris", tris.clone());
                    meshes.push(d);
                }
            }
        }
        let mut spec = Py::dict();
        spec.set("donor", pstr(&donor)).set("keep_textures", true).set("keep_materials", true).set("keep", keep);
        spec.set("textures", Py::List(texs)).set("materials", Py::List(mats)).set("meshes", Py::List(meshes));
        let (bytes, _) = crate::spica::build::build(&json::dumps_compact(&spec, true)).map_err(|e| Exit::Err(format!("the model could not be built: {e}")))?;
        models.push(bytes);
    }
    Ok(Imported { models, pictures, report: rep })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bch(code: &str) -> Option<Vec<u8>> {
        let root = std::env::var("DQXI_PROJECT_ROOT").map(PathBuf::from).unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../..").into());
        std::fs::read(root.join(format!("game_data/packs/3d/model/{code}/{code}.bch"))).ok()
    }

    #[test]
    fn an_untouched_model_stays_the_games() {
        for code in ["cha05001i", "cha01000a"] {
            let (Some(h), Some(l)) = (bch(&format!("{code}_h")), bch(&format!("{code}_l"))) else { return };
            let dir = std::env::temp_dir().join(format!("dqxi_outfit_glb_{code}_{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let glb = dir.join("a.glb");
            std::fs::write(&glb, crate::glb_write::build(&h, code, &[], false).unwrap().0).unwrap();
            let r = import(&glb, &glb, &[h.clone(), l], &dir).unwrap();
            assert_eq!((r.report, r.pictures.len()), (Report::default(), 0));
            let parts = |b: &[u8]| donor_info(b).ok().unwrap().meshes.iter().map(|m| m.name.clone()).collect::<Vec<_>>();
            assert_eq!(parts(&r.models[0]), parts(&h));
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn the_preview_reads_a_rebuilt_model() {
        let (Some(h), Some(other)) = (bch("cha05001i_h"), bch("cha05001a_h")) else { return };
        let dir = std::env::temp_dir().join(format!("dqxi_outfit_rebuilt_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (n, b) in [("was", &h), ("now", &other)] {
            std::fs::write(dir.join(format!("{n}.glb")), crate::glb_write::build(b, n, &[], false).unwrap().0).unwrap();
        }
        let r = import(&dir.join("was.glb"), &dir.join("now.glb"), &[h], &dir).unwrap();
        assert!(!r.report.changed.is_empty(), "{:?}", r.report);
        let built = &r.models[0];
        let seen = crate::bch::BchParser::new(built, Some("k".into())).unwrap().parse_model("m", &crate::h3d::maps_of("k", built).unwrap()).unwrap().unwrap();
        let (g, root) = crate::spica::open(built).unwrap();
        let model = rig::items(&g, root, "Models")[0];
        let truth: Vec<[f32; 3]> = rig::meshes(&g, model, &rig::bind_world(&rig::bones(&g, model))).iter().flat_map(|m| m.verts.iter().map(|v| v.pos)).collect();
        for m in &seen.meshes {
            for p in &m.positions {
                assert!(truth.iter().any(|t| (0..3).all(|k| (t[k] as f64 - p[k]).abs() < 2e-3)), "{}: {p:?} is no point of the model", m.name);
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `DQXI_GLB_STEP=export` writes <dir>/a.glb, any other value imports <dir>/<value>.glb: the Blender check.
    #[test]
    #[ignore]
    fn blender_steps() {
        let dir = PathBuf::from(std::env::var("DQXI_GLB_DIR").unwrap());
        let step = std::env::var("DQXI_GLB_STEP").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let h = bch("cha01000a_h").unwrap();
        if step == "export" {
            std::fs::write(dir.join("a.glb"), crate::glb_write::build(&h, "cha01000a_h", &[], false).unwrap().0).unwrap();
            return;
        }
        let r = import(&dir.join("a.glb"), &dir.join(format!("{step}.glb")), &[h, bch("cha01000a_l").unwrap()], &dir.join("work")).unwrap();
        println!("{:?} pictures {:?}", r.report, r.pictures.iter().map(|p| &p.0).collect::<Vec<_>>());
        for (s, b) in ["h", "l"].iter().zip(&r.models) {
            std::fs::write(dir.join(format!("{step}_{s}.bch")), b).unwrap();
        }
    }
}
