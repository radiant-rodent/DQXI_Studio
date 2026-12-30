//! Test builds with playtest shortcuts: port of `tools/playtest_build.py`.

use crate::paths::Shown;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::bxon::StructDecoder;
use crate::json::Py;
use crate::level_records::Level;
use crate::maps;
use crate::pack::Pack;
use crate::table::{Schemas, Table};
use crate::tools::ToolOut;

const ENTRY: &str = "b002_101a";

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

pub(crate) fn member_now(mod_dir: &Path, pack_rel: &str, member: &str, retail: &Path) -> Result<Vec<u8>, String> {
    let p = mod_dir.join("romfs").join(pack_rel);
    if p.is_file() {
        let bytes = fs::read(&p).map_err(|e| e.to_string())?;
        let pk = Pack::parse(&bytes)?;
        for e in &pk.entries {
            if e.name == member {
                return Ok(pk.raw[e.payload_offset..e.payload_offset + e.size].to_vec());
            }
        }
    }
    fs::read(retail).map_err(|e| format!("{}: {e}", retail.shown()))
}

pub(crate) fn stage(root: &Path, mod_dir: &Path, pack_rel: &str, member: &str, data: &[u8]) -> Result<(), String> {
    let orig_pack = root.join("game_data").join("romfs").join(pack_rel);
    let target = mod_dir.join("romfs").join(pack_rel);
    let base = if target.is_file() {
        &target
    } else if orig_pack.is_file() {
        &orig_pack
    } else {
        return Err(format!("no pack at mod or retail for {pack_rel}"));
    };
    let base_bytes = fs::read(base).map_err(|e| e.to_string())?;
    let built = crate::pack::rebuild(&base_bytes, member, data)?;
    if let Some(p) = target.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    fs::write(&target, &built).map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn map_id(root: &Path, mod_dir: &Path, level: &str) -> Result<u32, String> {
    let retail = root.join("game_data/packs/syscmn/level_map.bxon");
    let lm = member_now(mod_dir, "syscmn.pack", "level_map.bxon", &retail)?;
    let count = if lm.len() >= 0x24 && &lm[..4] == b"BXON" {
        u32le(&lm, 0x20) as usize
    } else {
        1454
    };
    for i in 0..count {
        let b = 0x2C + i * 28;
        if b + 4 > lm.len() {
            break;
        }
        let at = (b as u32).wrapping_add(u32le(&lm, b)) as usize;
        if at < lm.len() {
            let end = (at + 24).min(lm.len());
            let sl = &lm[at..end];
            let nul = sl.iter().position(|&c| c == 0).unwrap_or(sl.len());
            if String::from_utf8_lossy(&sl[..nul]) == level {
                return Ok(i as u32);
            }
        }
    }
    Err(format!("{level} has no level_map row"))
}

fn objects(root: &Path, raw: &[u8]) -> Result<Vec<Py>, String> {
    let structure = StructDecoder::new(raw)?.decode()?;
    maps::candidates(root, &structure, raw)
}

fn fmt_py_floats(v: &[f32; 3]) -> String {
    let parts: Vec<String> = v.iter().map(|&x| crate::json::py_float(x as f64)).collect();
    format!("[{}]", parts.join(", "))
}

fn arrive(root: &Path, mod_dir: &Path, level: &str, at: [f32; 3], entry: &str) -> Result<String, String> {
    let packs = root.join("game_data").join("packs");
    let rel = format!("level3d/{level}.pack");
    let mut raw = member_now(mod_dir, &rel, "level3d.bxon", &packs.join("level3d").join(level).join("level3d.bxon"))?;
    let objs = objects(root, &raw)?;
    let mut trig: Vec<&Py> = Vec::new();
    for o in &objs {
        let is_trig = o.get("kind").and_then(Py::as_str) == Some("trigger");
        let has_pos = o
            .get("field_offsets")
            .and_then(|fo| fo.get("position"))
            .and_then(Py::as_list)
            .is_some_and(|l| !l.is_empty());
        if is_trig && has_pos {
            trig.push(o);
        }
    }
    if trig.is_empty() {
        return Err(format!("{level} has no arrival point (+0x1B8 locator record) to move"));
    }
    let mut locs: Vec<u32> = Vec::new();
    for o in &trig {
        let offs = o.get("field_offsets").and_then(|fo| fo.get("position")).and_then(Py::as_list).unwrap();
        for (&val, off_py) in at.iter().zip(offs.iter()) {
            let off_s = off_py.as_str().ok_or("bad position offset")?;
            let off = usize::from_str_radix(off_s.trim_start_matches("0x").trim_start_matches("0X"), 16)
                .map_err(|e| e.to_string())?;
            raw[off..off + 4].copy_from_slice(&val.to_le_bytes());
        }
        if let Some(props) = o.get("props").and_then(Py::as_list) {
            for p in props {
                if p.get("name").and_then(Py::as_str) == Some("trigger id")
                    && let Some(v) = p.get("value").and_then(|x| match x {
                        Py::Int(i) => Some(*i as u32),
                        _ => None,
                    }) {
                        locs.push(v & 0xFF);
                        break;
                    }
            }
        }
    }
    let locator = locs
        .iter()
        .copied()
        .find(|&v| v >= 4)
        .or_else(|| if locs.contains(&2) { Some(2) } else { locs.first().copied() })
        .unwrap_or(0);
    stage(root, mod_dir, &rel, "level3d.bxon", &raw)?;

    let erel = format!("level3d/{entry}.pack");
    let mut eraw = member_now(mod_dir, &erel, "level3d.bxon", &packs.join("level3d").join(entry).join("level3d.bxon"))?;
    let word = (locator << 16) | map_id(root, mod_dir, level)?;
    let lvl = Level::new(&eraw)?;
    let mut n = 0usize;
    for arr in &lvl.arrays {
        if arr.esize == 24
            && let Some(pi) = arr.parent {
                let par = &lvl.arrays[pi];
                if par.esize == 1092 && arr.desc.wrapping_sub(par.block + arr.parent_index * par.esize) == 0x68 {
                    for k in 0..arr.count {
                        let pos = arr.block + k * 24 + 0x0C;
                        eraw[pos..pos + 4].copy_from_slice(&word.to_le_bytes());
                        n += 1;
                    }
                }
            }
    }
    if n == 0 {
        return Err(format!("{entry} has no exit to redirect"));
    }
    stage(root, mod_dir, &erel, "level3d.bxon", &eraw)?;
    Ok(format!(
        "{} arrival point(s) of {level} at {}; {n} exit(s) of {entry} lead there (locator {locator})",
        trig.len(),
        fmt_py_floats(&at)
    ))
}

fn only_monster(root: &Path, mod_dir: &Path, level: &str, row: u16) -> Result<String, String> {
    let packs = root.join("game_data").join("packs");
    let raw = member_now(mod_dir, &format!("level3d/{level}.pack"), "level3d.bxon", &packs.join("level3d").join(level).join("level3d.bxon"))?;
    let mut ids: HashSet<u32> = HashSet::new();
    for o in objects(root, &raw)? {
        if let Some(props) = o.get("props").and_then(Py::as_list) {
            for p in props {
                let nm = p.get("name").and_then(Py::as_str).unwrap_or("");
                if nm.starts_with("story ") && (nm.ends_with("· A") || nm.ends_with("· B"))
                    && let Some(Py::Int(v)) = p.get("value") {
                        let u = *v as u32;
                        if u != 0xFFFF_FFFF {
                            ids.insert(u);
                        }
                    }
            }
        }
    }
    if ids.is_empty() {
        return Err(format!("{level} has no encounter ids (monster zones / spawn points)"));
    }
    let mut t = member_now(mod_dir, "gamecmn.pack", "encount_table.bxon", &packs.join("gamecmn/encount_table.bxon"))?;
    let rows_off = 0x24 + u32le(&t, 0x24) as usize;
    let count = u32le(&t, 0x20) as usize;
    let mut hit = 0usize;
    for r in 0..count {
        let base = rows_off + r * 96;
        if !ids.contains(&u32le(&t, base + 0x5C)) {
            continue;
        }
        hit += 1;
        for i in 0..6 {
            let p = base + i * 10;
            if i == 0 {
                t[p..p + 2].copy_from_slice(&row.to_le_bytes());
                t[p + 2..p + 10].copy_from_slice(&[1, 2, 3, 2, 0, 0, 3, 0x40]);
            } else {
                t[p..p + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
                t[p + 2..p + 10].copy_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0x40]);
            }
        }
        for i in 0..5 {
            let p = base + 0x3C + i * 6;
            if i == 0 {
                t[p..p + 2].copy_from_slice(&row.to_le_bytes());
                t[p + 2..p + 6].copy_from_slice(&[1, 1, 2, 0x40]);
            } else {
                t[p..p + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
                t[p + 2..p + 6].copy_from_slice(&[0, 0, 0, 0x40]);
            }
        }
    }
    stage(root, mod_dir, "gamecmn.pack", "encount_table.bxon", &t)?;
    Ok(format!("{hit} encounter group(s) of {level} spawn only monster row {row}"))
}

fn only_skill(root: &Path, mod_dir: &Path, row: usize, skill: u16) -> Result<String, String> {
    let packs = root.join("game_data").join("packs");
    let mut raw = member_now(mod_dir, "battlecmn.pack", "enemy_action_array.bxon", &packs.join("battlecmn/enemy_action_array.bxon"))?;
    let off = 0x24 + u32le(&raw, 0x24) as usize + row * 8;
    let cnt = u32le(&raw, off) as usize;
    let rel = u32le(&raw, off + 4) as usize;
    let first = off + 4 + rel;
    for i in 0..cnt {
        let p = first + i * 18;
        raw[p..p + 2].copy_from_slice(&skill.to_le_bytes());
    }
    stage(root, mod_dir, "battlecmn.pack", "enemy_action_array.bxon", &raw)?;
    Ok(format!("monster row {row}: all {cnt} pool entries use skill {skill}"))
}

fn weapon(root: &Path, mod_dir: &Path, item_row: usize) -> Result<String, String> {
    let packs = root.join("game_data").join("packs");
    let data = member_now(mod_dir, "syscmn.pack", "item.bxon", &packs.join("syscmn/item.bxon"))?;
    let schemas = Schemas::load(root)?;
    let mut t = Table::new(&schemas, "syscmn/item.json", data)?;
    let icon = t.value(item_row, "icon")?.text();
    if !icon.starts_with("w_") {
        return Err(format!("item row {item_row} is not a weapon (icon '{icon}')"));
    }
    let kind: String = icon.chars().take(5).collect();
    let fields = ["field_model", "battle_model", "model_variant"];
    let models: Vec<_> = fields.iter().map(|f| t.value(item_row, f)).collect::<Result<_, _>>()?;
    let field_defs: Vec<_> = fields.iter().map(|f| t.field(f).cloned()).collect::<Result<_, _>>()?;
    let mut n = 0usize;
    for r in 0..t.len() {
        if t.value(r, "icon")?.text().starts_with(&kind) {
            for (fd, v) in field_defs.iter().zip(models.iter()) {
                t.write(r, fd, v)?;
            }
            n += 1;
        }
    }
    stage(root, mod_dir, "syscmn.pack", "item.bxon", &t.raw)?;
    Ok(format!("{n} {kind} rows show item row {item_row}'s models"))
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for e in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let p = e.path();
        let target = dst.join(e.file_name());
        if p.is_dir() {
            copy_dir_all(&p, &target)?;
        } else {
            fs::copy(&p, &target).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn run_cli(root: &Path, args: &[String]) -> ToolOut {
    let mut mod_dir = root.join("mod");
    let mut out_dir = root.join("build").join("test_mod");
    let mut level: Option<String> = None;
    let mut at_s: Option<String> = None;
    let mut entry = ENTRY.to_string();
    let mut only_mon: Option<u16> = None;
    let mut only_sk: Option<String> = None;
    let mut weap: Option<usize> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--mod" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    let p = PathBuf::from(v);
                    mod_dir = if p.is_absolute() { p } else { root.join(p) };
                }
            }
            "--out" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    let p = PathBuf::from(v);
                    out_dir = if p.is_absolute() { p } else { root.join(p) };
                }
            }
            "--level" => {
                i += 1;
                level = args.get(i).cloned();
            }
            "--at" => {
                i += 1;
                at_s = args.get(i).cloned();
            }
            "--entry" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    entry = v.clone();
                }
            }
            "--only-monster" => {
                i += 1;
                only_mon = args.get(i).and_then(|v| v.parse::<u16>().ok());
            }
            "--only-skill" => {
                i += 1;
                only_sk = args.get(i).cloned();
            }
            "--weapon" => {
                i += 1;
                weap = args.get(i).and_then(|v| v.parse::<usize>().ok());
            }
            other => {
                return ToolOut {
                    stdout: String::new(),
                    stderr: format!("usage: playtest_build.py\nplaytest_build.py: error: unrecognized argument: {other}\n"),
                    code: 2,
                };
            }
        }
        i += 1;
    }

    let res = (|| -> Result<String, String> {
        let out_abs = std::path::absolute(&out_dir).unwrap_or_else(|_| out_dir.clone());
        let mod_abs = std::path::absolute(&mod_dir).unwrap_or_else(|_| mod_dir.clone());
        if out_abs == mod_abs || out_abs.starts_with(&mod_abs) {
            return Err("the test folder must not be the mod folder".into());
        }
        if out_abs.exists() {
            fs::remove_dir_all(&out_abs).map_err(|e| e.to_string())?;
        }
        if mod_abs.is_dir() {
            copy_dir_all(&mod_abs, &out_abs)?;
        } else {
            fs::create_dir_all(out_abs.join("romfs")).map_err(|e| e.to_string())?;
        }
        let mut done = Vec::new();
        if let Some(ref at_str) = at_s {
            let lvl = level.as_deref().ok_or("--at needs --level")?;
            let coords: Vec<f32> = at_str
                .split(',')
                .map(|s| s.trim().parse::<f32>().map_err(|e| e.to_string()))
                .collect::<Result<_, _>>()?;
            if coords.len() != 3 {
                return Err("--at expects x,y,z".into());
            }
            done.push(arrive(root, &out_abs, lvl, [coords[0], coords[1], coords[2]], &entry)?);
        }
        if let Some(mon) = only_mon {
            let lvl = level.as_deref().ok_or("--only-monster needs --level")?;
            done.push(only_monster(root, &out_abs, lvl, mon)?);
        }
        if let Some(ref sk_str) = only_sk {
            let (r, s) = sk_str.split_once(':').ok_or("--only-skill expects ROW:SKILL")?;
            let row = r.parse::<usize>().map_err(|e| e.to_string())?;
            let skill = s.parse::<u16>().map_err(|e| e.to_string())?;
            done.push(only_skill(root, &out_abs, row, skill)?);
        }
        if let Some(w) = weap {
            done.push(weapon(root, &out_abs, w)?);
        }
        let tb = crate::game_version::to_json_indent1(&json!({"switches": done}));
        crate::extract::write_text(&out_abs.join("TEST_BUILD.json"), &tb).map_err(|e| e.to_string())?;
        let mut out = String::new();
        for d in &done {
            out.push_str(d);
            out.push('\n');
        }
        out.push_str(&format!("test build in {}\n", out_abs.shown()));
        Ok(out)
    })();
    match res {
        Ok(stdout) => ToolOut { stdout, stderr: String::new(), code: 0 },
        Err(msg) => ToolOut { stdout: String::new(), stderr: format!("{msg}\n"), code: 1 },
    }
}
