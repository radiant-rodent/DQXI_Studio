//! The demo mod "Cellar below the church" (RP3f part 3b): port of `tools/custom_room.py`. A donor house / church is
//! cloned into slot `b002_106a` with an imported room model, a checker texture, generated collision, another monster,
//! a chest item and an NPC line; the church exit leads there. Built from the ported pieces: `bch_edit` (model_import,
//! bch_texture_patch), `level_tools` (new_map clone, rcb from OBJ), `level_records::apply_ops`, `modfs::stage_member`
//! and the text bank rebuild.

use std::path::{Path, PathBuf};

use crate::json::{self, Py};
use crate::level_tools::{abs, read, write, write_text, Args, Exit, R};

/// The `CR_*` environment switches of the Python tool (bisecting knobs; the editor's button sets three of them).
#[derive(Clone, Debug, Default)]
pub struct Opts {
    /// `CR_DONOR=church`: clone the Heliodor church instead of the house
    pub church: bool,
    /// `CR_PLAIN`: "1" bare clone, "model" keep the donor model, "coll" keep the donor collision
    pub plain: String,
    /// `CR_SKIP`: monster, dup, lm, chest, text
    pub skip: Vec<String>,
    /// `CR_DUPID`: entity id of the extra NPC
    pub dup_id: Option<i64>,
}

impl Opts {
    pub fn from_env() -> Opts {
        let v = |k: &str| std::env::var(k).unwrap_or_default();
        Opts {
            church: v("CR_DONOR") == "church",
            plain: v("CR_PLAIN"),
            skip: v("CR_SKIP").split(',').filter(|s| !s.is_empty()).map(String::from).collect(),
            dup_id: std::env::var("CR_DUPID").ok().map(|s| s.trim().parse::<i64>().map_err(|_| s)).transpose().ok().flatten(),
        }
    }
    fn skips(&self, k: &str) -> bool {
        self.skip.iter().any(|s| s == k)
    }
}

struct Donor {
    name: &'static str,
    id: usize,
    npc: i64,
    npc_offset: &'static str,
    dup_pos: [f64; 3],
    footprint: (f64, f64, f64, f64),
}

fn donor(o: &Opts) -> Donor {
    if o.church {
        Donor { name: "b002_101a", id: 109, npc: 182, npc_offset: "0x152C", dup_pos: [0.0, 0.5, -3.0], footprint: (-4.0, 5.0, -5.0, 5.0) }
    } else {
        Donor { name: "b002_105a", id: 113, npc: 46, npc_offset: "0x1568", dup_pos: [-1.5, 0.0, -2.0], footprint: (-5.0, 5.0, -4.0, 4.0) }
    }
}

const SLOT: &str = "b002_106a";
const SLOT_ID: usize = 114;
const CHEST_ROW: usize = 101;

fn err<E: std::fmt::Display>(e: E) -> Exit {
    Exit::Err(e.to_string())
}

/// Python `str(float)` of the footprint numbers (`-5.0`, `3.0`) and the ints of the uv list.
fn num(x: f64) -> String {
    crate::pyrepr::float_repr(x)
}

/// `room_obj`: draw0 = a floor and back / left / right walls (both windings).
pub fn room_obj(x0: f64, x1: f64, z0: f64, z1: f64) -> String {
    let h = 3.0;
    let quads = [
        [(x0, 0.0, z0), (x1, 0.0, z0), (x1, 0.0, z1), (x0, 0.0, z1)],
        [(x0, 0.0, z0), (x1, 0.0, z0), (x1, h, z0), (x0, h, z0)],
        [(x0, 0.0, z0), (x0, 0.0, z1), (x0, h, z1), (x0, h, z0)],
        [(x1, 0.0, z0), (x1, 0.0, z1), (x1, h, z1), (x1, h, z0)],
    ];
    // the 0s in the tuples are Python ints, h is 3.0 (a float), the footprint values are floats
    let y = |v: f64| if v == 0.0 { "0".to_string() } else { num(v) };
    let mut out = vec!["o draw0".to_string()];
    for q in &quads {
        for &(a, b, c) in q {
            out.push(format!("v {} {} {}", num(a), y(b), num(c)));
        }
    }
    for _ in &quads {
        for (u, v) in [(0, 0), (3, 0), (3, 1), (0, 1)] {
            out.push(format!("vt {u} {v}"));
        }
    }
    for k in 0..quads.len() {
        let i = 4 * k + 1;
        out.push(format!("f {i}/{i} {0}/{0} {1}/{1} {2}/{2}", i + 1, i + 2, i + 3));
        out.push(format!("f {2}/{2} {1}/{1} {0}/{0} {i}/{i}", i + 1, i + 2, i + 3));
    }
    out.join("\n")
}

fn pe(e: crate::bch_edit::PErr) -> Exit {
    e.into()
}

fn build_model(root: &Path, work: &Path, d: &Donor) -> R<PathBuf> {
    use crate::bch_edit as be;
    let src = root.join("game_data").join("packs").join("3d").join("bg").join(d.name).join(format!("{}.bch", d.name));
    let raw = read(&src)?;
    let draws = be::draw_calls(&raw).map_err(pe)?.len();
    let (x0, x1, z0, z1) = d.footprint;
    let first = room_obj(x0, x1, z0, z1);
    let nv = first.lines().filter(|l| l.starts_with("v ")).count();
    let mut lines = vec![first];
    for k in 1..draws {
        let base = nv + 3 * (k - 1);
        lines.extend([
            format!("o draw{k}"),
            "v 0 -50 0".into(),
            "v 0.01 -50 0".into(),
            "v 0 -50 0.01".into(),
            "vt 0 0".into(),
            "vt 1 0".into(),
            "vt 0 1".into(),
            format!("f {} {} {}", base + 1, base + 2, base + 3),
        ]);
    }
    let obj = work.join("room_all.obj");
    let text = lines.join("\n") + "\n";
    write_text(&obj, &text)?;
    let maps = be::load_skin_map(root);
    let (data, _) = be::import_scene(&raw, &text, be::source_key(root, &src), &maps).map_err(pe)?;
    let textures = be::texture_infos(&data).map_err(pe)?;
    let name = if d.name == "b002_105a" {
        "tj_b002_wood01".to_string()
    } else {
        textures.first().ok_or_else(|| Exit::Err("IndexError: list index out of range".into()))?.name.clone()
    };
    let checker = root.join("tools").join("assets").join("custom_room").join("checker.png");
    let data = be::replace_texture(&data, &name, &checker, true).map_err(pe)?;
    let out = work.join("room.bch");
    write(&out, &data)?;
    Ok(out)
}

fn build_collision(root: &Path, work: &Path, d: &Donor) -> R<PathBuf> {
    let src = root.join("game_data").join("packs").join("3d").join("bg").join(d.name).join(format!("{}_chit.rcb", d.name));
    let obj = root.join("tools").join("assets").join("custom_room").join("open_walls.obj");
    let text = String::from_utf8_lossy(&read(&obj)?).replace("\r\n", "\n").replace('\r', "\n");
    let out = work.join(format!("{SLOT}_chit.rcb"));
    write(&out, &crate::level_tools::rcb_from_obj(&read(&src)?, &text, None, 0)?)?;
    Ok(out)
}

fn scene_actors(root: &Path, d: &Donor) -> R<Vec<Vec<(String, Py)>>> {
    let scene = json::load_file(&root.join("game_assets").join("maps").join(d.name).join("scene.json")).map_err(err)?;
    let mut out = vec![];
    for obj in scene.get("objects").and_then(|o| o.as_list()).unwrap_or(&[]) {
        if obj.get("kind").and_then(|k| k.as_str()) != Some("actor") {
            continue;
        }
        let props = obj
            .get("props")
            .and_then(|p| p.as_list())
            .unwrap_or(&[])
            .iter()
            .filter_map(|p| Some((p.get("name")?.as_str()?.to_string(), p.clone())))
            .collect();
        out.push(props);
    }
    Ok(out)
}

fn prop<'a>(props: &'a [(String, Py)], k: &str) -> R<&'a Py> {
    props.iter().rev().find(|(n, _)| n == k).map(|(_, p)| p).ok_or_else(|| Exit::Err(format!("KeyError: {}", crate::pyrepr::str_repr(k))))
}

fn int_of(v: Option<&Py>) -> Option<i64> {
    match v {
        Some(Py::Int(i)) => Some(*i),
        Some(Py::Bool(b)) => Some(*b as i64),
        _ => None,
    }
}

/// `level_edits`: the class-0x300 actor (the monster) gets another row of the region table.
fn level_edits(root: &Path, raw: &[u8], monster: Option<i64>, d: &Donor) -> R<Vec<u8>> {
    let mut out = raw.to_vec();
    for props in scene_actors(root, d)? {
        if int_of(prop(&props, "entity class")?.get("value")) == Some(0x300)
            && let Some(m) = monster {
                let off = prop(&props, "entity id")?.get("offset").and_then(|o| o.as_str()).unwrap_or("");
                let off = usize::from_str_radix(off.trim_start_matches("0x").trim_start_matches("0X"), 16).map_err(err)?;
                if off + 2 > out.len() {
                    return Err(Exit::Err("struct.error: pack_into requires a buffer of at least 2 bytes".into()));
                }
                out[off..off + 2].copy_from_slice(&(m as u16).to_le_bytes());
            }
    }
    Ok(out)
}

fn pick_monster_row(root: &Path, avoid: i64) -> R<Option<i64>> {
    let doc = json::load_file(&root.join("game_assets").join("maps").join("entity_models.json")).map_err(err)?;
    let rows = doc.get("npc_tables").and_then(|t| t.get("20")).and_then(|r| r.as_list()).unwrap_or(&[]);
    for (i, name) in rows.iter().enumerate() {
        let s = name.as_str().unwrap_or("");
        let mut c = s.chars();
        if i as i64 != avoid && c.next() == Some('m') && c.next().is_some_and(|x| x.is_ascii_digit()) {
            return Ok(Some(i as i64));
        }
    }
    Ok(None)
}

/// `edit_church_exit`: every exit record of the church leads to the slot.
fn edit_church_exit(root: &Path, work: &Path) -> R<PathBuf> {
    let mut lvl = read(&root.join("game_data").join("packs").join("level3d").join("b002_101a").join("level3d.bxon"))?;
    let level = crate::level_records::Level::new(&lvl).map_err(err)?;
    for arr in &level.arrays {
        let Some(p) = arr.parent.map(|i| &level.arrays[i]) else { continue };
        if arr.esize == 24 && p.esize == 1092 {
            let base = p.block + arr.parent_index * p.esize;
            if arr.desc.wrapping_sub(base) == 0x68 {
                for n in 0..arr.count {
                    let b = arr.block + n * 24 + 0x0C;
                    let w = u32::from_le_bytes(lvl[b..b + 4].try_into().unwrap());
                    lvl[b..b + 4].copy_from_slice(&((w & 0xFFFF0000) | SLOT_ID as u32).to_le_bytes());
                }
            }
        }
    }
    let out = work.join("b002_101a.bxon");
    write(&out, &lvl)?;
    Ok(out)
}

fn chest_table(root: &Path, work: &Path, item: i64) -> R<PathBuf> {
    let mut raw = read(&root.join("game_data").join("packs").join("fieldcmn").join("fixed_drop_param.bxon"))?;
    let at = 0x2C + 8 * CHEST_ROW;
    raw[at..at + 2].copy_from_slice(&(item as u16).to_le_bytes());
    raw[at + 2..at + 4].copy_from_slice(&1u16.to_le_bytes());
    let out = work.join("fixed_drop_param.bxon");
    write(&out, &raw)?;
    Ok(out)
}

fn npc_dialogue(root: &Path, work: &Path, line: &str, d: &Donor) -> R<PathBuf> {
    let key = "param/region/r021/npc_ie";
    let bank = crate::text::import_bank(root, key, &crate::text::Retail::load(root)).map_err(err)?;
    let doc = crate::text::read_bank_json(&root.join("game_assets").join("text").join("banks").join(format!("{key}.json"))).map_err(err)?;
    let talks = json::load_file(&root.join("game_assets").join("maps").join("npc_talks.json")).map_err(err)?;
    let mut mine: Vec<Py> = vec![];
    let ch = talks.get("regions").and_then(|r| r.get("21")).and_then(|r| r.get("characters")).and_then(|c| c.get(&d.npc.to_string()));
    let ch = ch.ok_or_else(|| Exit::Err(format!("KeyError: {}", crate::pyrepr::str_repr(&d.npc.to_string()))))?;
    for talk in ch.get("talks").and_then(|t| t.as_list()).unwrap_or(&[]) {
        for variant in talk.get("variants").and_then(|v| v.as_list()).unwrap_or(&[]) {
            for ln in variant.as_list().unwrap_or(&[]) {
                match ln.get("e") {
                    None | Some(Py::Null) => {}
                    Some(e) => mine.push(e.clone()),
                }
            }
        }
    }
    // {offset: text} in document order (a repeated offset keeps its first place)
    let mut texts: Vec<(usize, String)> = vec![];
    for e in doc.get("entries").and_then(|e| e.as_list()).unwrap_or(&[]) {
        let off = int_of(e.get("offset")).or_else(|| e.get("offset").and_then(|o| o.as_str()).and_then(|s| s.trim().parse().ok())).ok_or_else(|| Exit::Err("KeyError: 'offset'".into()))? as usize;
        let text = if e.get("id").is_some_and(|id| mine.contains(id)) { line.to_string() } else { e.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string() };
        match texts.iter_mut().find(|(o, _)| *o == off) {
            Some(slot) => slot.1 = text,
            None => texts.push((off, text)),
        }
    }
    let out = work.join("npc_ie.bxon");
    write(&out, &crate::text::rebuild_bank(&bank.data, &texts).map_err(err)?)?;
    Ok(out)
}

fn stage(root: &Path, pack: &str, member: &str, file: &Path, mod_dir: &Path, work: &Path) -> R<()> {
    crate::modfs::stage_member(root, pack, member, &read(file)?, mod_dir, Some(&work.join("staged"))).map_err(err)?;
    Ok(())
}

/// `build(mod, item, line)`: the result dict (slot, map id, monster row, chest item, written files).
pub fn build(root: &Path, mod_text: &Path, item: i64, line: &str, o: &Opts) -> R<Py> {
    let d = donor(o);
    let mod_dir = abs(root, &mod_text.to_string_lossy());
    let work = root.join("build").join("custom_room").join("work");
    crate::level_tools::mkdirs(&work)?;
    let bch = if o.plain == "1" || o.plain == "model" { None } else { Some(build_model(root, &work, &d)?) };
    // new_map.clone: the printed lines are the written files
    let mut args = vec![d.name.to_string(), SLOT.to_string(), mod_text.to_string_lossy().into_owned()];
    if let Some(b) = &bch {
        args.extend(["--bch".to_string(), b.to_string_lossy().into_owned()]);
    }
    let written: Vec<String> = crate::level_tools::cmd_new_map(root, &args)?.lines().map(String::from).collect();
    if o.plain != "1" && o.plain != "coll" {
        let chit = build_collision(root, &work, &d)?;
        let pk = mod_dir.join("romfs").join("3d").join("bg").join(format!("{SLOT}.pack"));
        let rebuilt = crate::pack::rebuild(&read(&pk)?, &format!("{SLOT}_chit.rcb"), &read(&chit)?).map_err(err)?;
        write(&pk, &rebuilt)?;
    }
    let base = read(&root.join("game_data").join("packs").join("level3d").join(d.name).join("level3d.bxon"))?;
    let mut avoid = None;
    for props in scene_actors(root, &d)? {
        if int_of(prop(&props, "entity class")?.get("value")) == Some(0x300) {
            avoid = Some(prop(&props, "entity id")?.get("value").cloned().unwrap_or(Py::Null));
        }
    }
    let monster = if o.skips("monster") {
        None
    } else {
        let a = match &avoid {
            Some(Py::Null) | None => -1,
            Some(v) => int_of(Some(v)).unwrap_or(-1),
        };
        pick_monster_row(root, a)?
    };
    let edited = work.join("level3d.bxon");
    let mut patched = level_edits(root, &base, monster, &d)?;
    if !o.skips("dup") {
        let mut set = Py::dict();
        let mut props = Py::dict();
        props.set("entity id", o.dup_id.unwrap_or(d.npc));
        set.set("position", Py::List(d.dup_pos.iter().map(|&v| Py::Float(v)).collect())).set("props", props);
        let mut op = Py::dict();
        op.set("op", "duplicate").set("offset", d.npc_offset).set("set", set);
        patched = crate::level_records::apply_ops(root, &patched, &[op]).map_err(err)?.0;
    }
    write(&edited, &patched)?;
    stage(root, &format!("level3d/{SLOT}.pack"), "level3d.bxon", &edited, &mod_dir, &work)?;
    // the slot's level_map row takes the donor's parameters but keeps its own name pointer
    let mut lm = read(&root.join("game_data").join("packs").join("syscmn").join("level_map.bxon"))?;
    let (src_row, dst_row) = (0x2C + d.id * 28, 0x2C + SLOT_ID * 28);
    let own: [u8; 4] = lm[dst_row..dst_row + 4].try_into().unwrap();
    let row: Vec<u8> = lm[src_row..src_row + 28].to_vec();
    lm[dst_row..dst_row + 28].copy_from_slice(&row);
    lm[dst_row..dst_row + 4].copy_from_slice(&own);
    let lmf = work.join("level_map.bxon");
    write(&lmf, &lm)?;
    if !o.skips("lm") {
        stage(root, "syscmn.pack", "level_map.bxon", &lmf, &mod_dir, &work)?;
    }
    stage(root, "level3d/b002_101a.pack", "level3d.bxon", &edit_church_exit(root, &work)?, &mod_dir, &work)?;
    if !o.skips("chest") {
        stage(root, "fieldcmn.pack", "fixed_drop_param.bxon", &chest_table(root, &work, item)?, &mod_dir, &work)?;
    }
    if !o.skips("text") {
        stage(root, "param/region/r021.pack", "npc_ie.bxon", &npc_dialogue(root, &work, line, &d)?, &mod_dir, &work)?;
    }
    let mut r = Py::dict();
    r.set("slot", SLOT)
        .set("map_id", SLOT_ID)
        .set("monster_row", monster.map(Py::Int).unwrap_or(Py::Null))
        .set("chest_item", item)
        .set("files", Py::List(written.into_iter().map(Py::Str).collect()));
    Ok(r)
}

/// `python tools/custom_room.py build [--mod DIR] [--item N] [--line TEXT]` (with the `CR_*` environment switches)
pub fn cmd(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(args, &[("--mod", 1), ("--item", 1), ("--line", 1)], &[])?;
    a.choice(0, "cmd", &["build"])?;
    if a.pos.len() > 1 {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[1..].join(" "))));
    }
    let mod_text = match a.opt("--mod") {
        Some(m) => PathBuf::from(m),
        None => root.join("build").join("custom_room").join("mod"),
    };
    let item = a.int("--item")?.unwrap_or(2);
    let line = a.opt("--line").unwrap_or("ようこそ\u{3000}ちかしつへ！");
    let info = build(root, &mod_text, item, line, &Opts::from_env())?;
    Ok(json::dumps_utf8_with_indent(&info, 1) + "\n")
}
