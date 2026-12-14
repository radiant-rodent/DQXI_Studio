//! Port of `tools/field_anim_map.py`: give a monster family's `_fld.pack` a `field.bxon` (ActionSequenceBin:
//! field action -> clip names) copied from a donor whose clips all exist in the family's `motion_fld.bch`.
//! The clip names come from the BCH itself (`BchParser::skeletal_animation_names`, what `BchBuild clipdump`
//! printed for the Python tool).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::json::{self, Py};
use crate::level_tools::{abs, pstr, Args, Exit, R};
use crate::pack::{ascii_replace, Pack};

fn u32le(d: &[u8], o: usize) -> Result<u32, String> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| "unpack_from: buffer too small".to_string())
}

fn cstr_at(d: &[u8], pos: usize) -> String {
    let end = d[pos..].iter().position(|&b| b == 0).map(|e| pos + e).unwrap_or(d.len());
    ascii_replace(&d[pos..end])
}

/// `parse_field_bxon_clips`: [(action, [clips])].
pub fn field_bxon_clips(data: &[u8]) -> Result<Vec<(String, Vec<String>)>, String> {
    if data.len() < 0x34 || &data[..4] != b"BXON" {
        return Err("not a valid BXON ActionSequenceBin".into());
    }
    let (count, rel) = (u32le(data, 0x2C)?, u32le(data, 0x30)?);
    let base = 0x30 + rel as usize;
    let wrap = |a: usize, b: u32| ((a as u64 + b as u64) & 0xFFFF_FFFF) as usize;
    let mut out = vec![];
    for i in 0..count as usize {
        let e = base + i * 56;
        if e + 56 > data.len() {
            return Err("truncated ActionSequenceBin entry".into());
        }
        let nrel = u32le(data, e + 0x30)?;
        let mut aname = String::new();
        if nrel != 0 {
            let npos = wrap(e + 0x30, nrel);
            if npos < data.len() {
                aname = cstr_at(data, npos);
            }
        }
        let (ccount, crel) = (u32le(data, e + 8)?, u32le(data, e + 0xC)?);
        let mut clips = vec![];
        if ccount != 0 && crel != 0 {
            let cbase = wrap(e + 0xC, crel);
            for j in 0..ccount as usize {
                let ce = cbase + j * 20;
                if ce + 20 > data.len() {
                    break;
                }
                let srel = u32le(data, ce)?;
                if srel != 0 {
                    let spos = wrap(ce, srel);
                    if spos < data.len() {
                        let clip = cstr_at(data, spos);
                        if !clip.is_empty() {
                            clips.push(clip);
                        }
                    }
                }
            }
        }
        out.push((aname, clips));
    }
    Ok(out)
}

/// The clip names of a motion BCH.
pub fn bch_clip_names(bch: &[u8]) -> Result<BTreeSet<String>, String> {
    let p = crate::bch::BchParser::new(bch, None).map_err(|e| format!("BchBuild clipdump failed: {e}"))?;
    Ok(p.skeletal_animation_names()?.into_iter().filter_map(|n| n.split_whitespace().next().map(str::to_string)).collect())
}

fn member(p: &Pack, name: &str) -> Option<Vec<u8>> {
    p.entries.iter().find(|e| e.name == name).map(|e| p.data(e).to_vec())
}

fn donor_clips(pack_path: &Path) -> Result<Option<BTreeSet<String>>, String> {
    let pk = Pack::parse(&std::fs::read(pack_path).map_err(|e| e.to_string())?)?;
    let Some(bx) = member(&pk, "field.bxon") else { return Ok(None) };
    Ok(Some(field_bxon_clips(&bx)?.into_iter().flat_map(|(_, c)| c).collect()))
}

/// `find_matching_donor`: (family, pack, sorted clips).
fn find_donor(motion: &Path, target: &BTreeSet<String>, donor: Option<&str>) -> Result<(String, PathBuf, Vec<String>), String> {
    if let Some(d) = donor {
        let pk = motion.join(format!("{d}_fld.pack"));
        if !pk.is_file() {
            return Err(format!("donor pack {} not found", pstr(&pk)));
        }
        let clips = donor_clips(&pk)?.ok_or_else(|| format!("donor {d} has no field.bxon"))?;
        let missing: Vec<&String> = clips.difference(target).collect();
        if !missing.is_empty() {
            return Err(format!(
                "donor {d} references clip(s) missing from target motion_fld.bch: {}",
                missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        return Ok((d.to_string(), pk, clips.into_iter().collect()));
    }
    let m161 = motion.join("m161_fld.pack");
    if m161.is_file()
        && let Some(clips) = donor_clips(&m161)?
            && clips.is_subset(target) {
                return Ok(("m161".into(), m161, clips.into_iter().collect()));
            }
    let mut packs: Vec<(String, PathBuf)> = std::fs::read_dir(motion)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(n, p)| n.to_lowercase().ends_with("_fld.pack") && p.is_file())
        .collect();
    packs.sort_by_key(|(n, _)| n.to_lowercase());
    for (name, pk_path) in packs {
        let pk = Pack::parse(&std::fs::read(&pk_path).map_err(|e| e.to_string())?)?;
        let names: BTreeSet<&str> = pk.entries.iter().map(|e| e.name.as_str()).collect();
        if names != ["field.bxon", "motion_fld.bch"].into_iter().collect() {
            continue;
        }
        let bx = member(&pk, "field.bxon").unwrap();
        let clips: BTreeSet<String> = field_bxon_clips(&bx)?.into_iter().flat_map(|(_, c)| c).collect();
        if !clips.is_empty() && clips.is_subset(target) {
            let stem = &name[..name.len() - ".pack".len()];
            let fam = stem.strip_suffix("_fld").unwrap_or(stem);
            return Ok((fam.to_string(), pk_path, clips.into_iter().collect()));
        }
    }
    Err(format!(
        "no retail 2-member _fld.pack matches target clips ({})",
        target.iter().map(String::as_str).collect::<Vec<_>>().join(", ")
    ))
}

fn add(root: &Path, family: &str, mod_dir: &Path, mod_text: &Path, donor: Option<&str>) -> Result<Py, String> {
    let motion = root.join("game_data").join("romfs").join("3d").join("motion");
    let mod_pack = mod_dir.join("romfs").join("3d").join("motion").join(format!("{family}_fld.pack"));
    let retail_pack = motion.join(format!("{family}_fld.pack"));
    let src_pack = if mod_pack.is_file() { mod_pack.clone() } else { retail_pack.clone() };
    if !src_pack.is_file() {
        return Err(format!("motion pack not found for {family}: {}", pstr(&retail_pack)));
    }
    let pk = Pack::parse(&std::fs::read(&src_pack).map_err(|e| e.to_string())?)?;
    let src_text = if src_pack == mod_pack { mod_text.join("romfs").join("3d").join("motion").join(format!("{family}_fld.pack")) } else { retail_pack };
    let bch = member(&pk, "motion_fld.bch").ok_or_else(|| format!("{} has no motion_fld.bch", pstr(&src_text)))?;
    let target = bch_clip_names(&bch)?;
    let (donor_name, donor_pack, clips) = find_donor(&motion, &target, donor)?;
    let out_pack = mod_dir.join("romfs").join("3d").join("motion").join(format!("{family}_fld.pack"));
    let built = crate::pack::rebuild(&std::fs::read(&donor_pack).map_err(|e| e.to_string())?, "motion_fld.bch", &bch)
        .map_err(|e| if e.starts_with("pack has no member") { format!("{} has no member 'motion_fld.bch'", pstr(&donor_pack)) } else { e })?;
    std::fs::create_dir_all(out_pack.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&out_pack, &built).map_err(|e| e.to_string())?;
    let mut r = Py::dict();
    r.set("family", family).set("donor", donor_name).set("clips", clips);
    r.set("out", pstr(&mod_text.join("romfs").join("3d").join("motion").join(format!("{family}_fld.pack"))));
    Ok(r)
}

/// `python tools/field_anim_map.py add FAMILY [--donor D] [--mod DIR]`
pub fn cmd(root: &Path, args: &[String]) -> R<String> {
    let a = Args::parse(args, &[("--donor", 1), ("--mod", 1)], &[])?;
    match a.pos.first().map(String::as_str) {
        Some("add") => {}
        Some(other) => return Err(Exit::Usage(format!("argument cmd: invalid choice: '{other}' (choose from 'add')"))),
        None => return Err(Exit::Usage("the following arguments are required: cmd".into())),
    }
    let family = a.pos.get(1).ok_or_else(|| Exit::Usage("the following arguments are required: family".into()))?;
    let mod_text = a.opt("--mod").map(PathBuf::from).unwrap_or_else(|| root.join("mod"));
    let mod_dir = abs(root, &mod_text.to_string_lossy());
    match add(root, family, &mod_dir, &mod_text, a.opt("--donor")) {
        Ok(r) => Ok(json::dumps_compact(&r, true) + "\n"),
        // main() prints "error: <exception>" and returns 1
        Err(e) => Err(Exit::Sys(format!("error: {e}"))),
    }
}

