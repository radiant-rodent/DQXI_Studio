//! The mod workspace (`mod/romfs/<pack>`, LayeredFS layout): port of `tools/export_mod.stage_member`,
//! `_refuse_shrinking_grown_table`, `mirror_grown_tables` and `table_edit.py save-mod`.

use crate::pack::{self, Pack};
use std::path::{Path, PathBuf};

fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn bxon_count(data: &[u8]) -> Option<u32> {
    (data.len() >= 0x28 && &data[..4] == b"BXON").then(|| u32::from_le_bytes(data[0x20..0x24].try_into().unwrap()))
}

fn member_of(pack_bytes: &[u8], member: &str) -> Result<Option<Vec<u8>>, String> {
    let p = Pack::parse(pack_bytes)?;
    Ok(p.entries.iter().find(|e| e.name == member).map(|e| p.data(e).to_vec()))
}

/// A grown table (table_extend) must never be replaced by a copy with fewer rows: code.bin expects the
/// grown count and the game would crash.
fn refuse_shrinking(pack_rel: &str, member: &str, replacement: &[u8], target: &Path) -> Result<(), String> {
    if !crate::table_extend::grown_members().iter().any(|(p, m)| *p == pack_rel && *m == member) || !target.is_file() {
        return Ok(());
    }
    let cur = member_of(&std::fs::read(target).map_err(|e| e.to_string())?, member)?;
    let (mut a, mut b) = (bxon_count(cur.as_deref().unwrap_or(&[])), bxon_count(replacement));
    if member == "item_kana_order.bxon"
        && let Some(cur) = &cur {
            let w = |d: &[u8]| d.get(0x20..0x24).map(|s| u32::from_le_bytes(s.try_into().unwrap()));
            a = w(cur);
            b = w(replacement);
        }
    if let (Some(a), Some(b)) = (a, b)
        && b < a {
            return Err(format!(
                "{pack_rel}:{member} in the mod has {a} rows (new entries were added), the replacement only {b}. It was read before the new rows existed; reopen it and redo the change."
            ));
        }
    Ok(())
}

fn mtime_ns(p: &Path) -> i64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

/// Mirror edited and grown `.bxon` tables of this pack to `build/mod_tables/<pack>/<member>` plus
/// `index.json` (the mod pack's size and mtime), so the editor reopens the mod's copy of ANY
/// staged table (grown or non-grown, e.g. `enemy_category`, `encount_table`, `scenario_battle`)
/// instead of silently falling back to retail `game_data/packs/`.
fn mirror_mod_tables(root: &Path, pack_rel: &str, staged_member: &str, built: &[u8], target: &Path) -> Result<(), String> {
    if !pack_rel.ends_with(".pack") {
        return Ok(());
    }
    let pack_stem = &pack_rel[..pack_rel.len() - 5];
    let mod_tables = root.join("build").join("mod_tables");
    let index_file = mod_tables.join("index.json");
    // a Python dict: existing keys keep their place, new ones go last
    let mut index = match std::fs::read_to_string(&index_file).ok().and_then(|s| crate::json::loads(&s).ok()) {
        Some(v @ crate::json::Py::Dict(_)) => v,
        _ => crate::json::Py::dict(),
    };
    let mut wanted: std::collections::HashSet<String> = crate::table_extend::grown_members()
        .iter()
        .filter(|(p, _)| *p == pack_rel)
        .map(|(_, m)| (*m).to_string())
        .collect();
    if staged_member.ends_with(".bxon") {
        wanted.insert(staged_member.to_string());
    }
    // Refresh all previously mirrored tables belonging to this same pack so their (size, mtime_ns)
    // stamp remains valid after another member of the pack is staged.
    if let crate::json::Py::Dict(entries) = &index {
        let prefix = format!("{pack_stem}/");
        for (rel, val) in entries {
            if matches!(val.get("pack"), Some(crate::json::Py::Str(p)) if p == pack_rel)
                && let Some(member_stem) = rel.strip_prefix(&prefix)
            {
                wanted.insert(format!("{member_stem}.bxon"));
            }
        }
    }
    if wanted.is_empty() {
        return Ok(());
    }
    let size = std::fs::metadata(target).map(|m| m.len()).unwrap_or(0);
    let mtime = mtime_ns(target);
    let p = Pack::parse(built)?;
    for e in &p.entries {
        if !wanted.contains(e.name.as_str()) || !e.name.ends_with(".bxon") {
            continue;
        }
        let rel = format!("{pack_stem}/{}", &e.name[..e.name.len() - 5]);
        let out = mod_tables.join(format!("{rel}.bxon"));
        std::fs::create_dir_all(out.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&out, p.data(e)).map_err(|e| e.to_string())?;
        let mut entry = crate::json::Py::dict();
        entry.set("pack", pack_rel).set("size", size).set("mtime_ns", mtime);
        index.set(&rel, entry);
    }
    std::fs::create_dir_all(&mod_tables).map_err(|e| e.to_string())?;
    let text = crate::json::dumps_with_indent(&index, 1);
    crate::extract::write_text(&index_file, &text).map_err(|e| e.to_string())
}

/// Renews the mirrored tables from the mod's packs: after a version switch or a patch update the packs in
/// `mod/romfs` are other ones, and a table read from an old mirror (or from the game) would hide edits.
pub fn refresh_mirror(root: &Path) -> Result<(), String> {
    let index_file = root.join("build").join("mod_tables").join("index.json");
    let Some(index) = std::fs::read_to_string(&index_file).ok().and_then(|s| crate::json::loads(&s).ok()) else { return Ok(()) };
    let mut packs: Vec<String> = index.items().iter().filter_map(|(_, v)| v.get("pack").and_then(|p| p.as_str()).map(String::from)).collect();
    packs.sort();
    packs.dedup();
    for pack in packs {
        let target = root.join("mod").join("romfs").join(&pack);
        if let Ok(data) = std::fs::read(&target) {
            mirror_mod_tables(root, &pack, "", &data, &target)?;
        }
    }
    Ok(())
}

pub struct Staged {
    pub pack: String,
    pub member: String,
    pub mod_file: PathBuf,
    pub size: usize,
    pub original_size: u64,
    pub sha256: String,
}

/// `export_mod.stage_member`: rebuild `<pack_rel>` with `member` replaced and store it in
/// `<mod_dir>/romfs`. Builds on the mod's copy when it already has this pack (a second member edit in
/// the same pack keeps the first one).
pub fn stage_member(root: &Path, pack_rel: &str, member: &str, replacement: &[u8], mod_dir: &Path, work_dir: Option<&Path>) -> Result<Staged, String> {
    stage_member_inner(root, pack_rel, member, replacement, mod_dir, work_dir, false)
}

/// Same as [`stage_member`], but allows intentionally shrinking a grown table (used when deleting
/// custom rows in `table_extend` alongside updating `code.bin` counts).
pub fn stage_member_allow_shrink(root: &Path, pack_rel: &str, member: &str, replacement: &[u8], mod_dir: &Path, work_dir: Option<&Path>) -> Result<Staged, String> {
    stage_member_inner(root, pack_rel, member, replacement, mod_dir, work_dir, true)
}

fn stage_member_inner(root: &Path, pack_rel: &str, member: &str, replacement: &[u8], mod_dir: &Path, work_dir: Option<&Path>, allow_shrink: bool) -> Result<Staged, String> {
    let pack_rel = pack_rel.replace('\\', "/");
    let pack_rel = pack_rel.trim_start_matches('/');
    let original_pack = root.join("game_data").join("romfs").join(pack_rel);
    if !original_pack.is_file() {
        return Err(format!("no retail pack at game_data/romfs/{pack_rel}"));
    }
    let built_out = work_dir.map(Path::to_path_buf).unwrap_or_else(|| root.join("build").join("staged")).join(pack_rel);
    let target = mod_dir.join("romfs").join(pack_rel);
    let base = if target.is_file() { target.clone() } else { original_pack.clone() };
    if !allow_shrink {
        refuse_shrinking(pack_rel, member, replacement, &target)?;
    }
    let built = pack::rebuild(&std::fs::read(&base).map_err(|e| e.to_string())?, member, replacement)
        .map_err(|e| if e.starts_with("pack has no member") { format!("{} has no member {member:?}", base.display()) } else { e })?;
    std::fs::create_dir_all(built_out.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&built_out, &built).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(target.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&target, &built).map_err(|e| e.to_string())?;
    let same = |a: &Path, b: &Path| std::path::absolute(a).ok() == std::path::absolute(b).ok();
    if same(mod_dir, &root.join("mod")) {
        mirror_mod_tables(root, pack_rel, member, &built, &target)?;
    }
    Ok(Staged {
        pack: format!("/{pack_rel}"),
        member: member.to_string(),
        mod_file: target,
        size: built.len(),
        original_size: std::fs::metadata(&original_pack).map(|m| m.len()).unwrap_or(0),
        sha256: sha256_hex(&built),
    })
}

/// `table_edit.pack_of`: RomFS pack and member for a table path ("syscmn/item.json").
pub fn pack_of(table: &str) -> (String, String) {
    let t = table.replace('\\', "/");
    let (dir, file) = t.rsplit_once('/').unwrap_or(("", &t));
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    (format!("{dir}.pack"), format!("{stem}.bxon"))
}

fn grouped(n: u64) -> String {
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

/// `table_edit.py save-mod TABLE --patched FILE`: the containing pack rebuilt into `mod/romfs`.
/// Returns the line Python prints.
pub fn save_mod(root: &Path, table: &str, patched: &[u8], mod_dir: Option<&Path>) -> Result<String, String> {
    let (pack_name, member) = pack_of(table);
    if !root.join("game_data").join("romfs").join(&pack_name).is_file() {
        return Err(format!("missing RomFS pack {}", root.join("game_data").join("romfs").join(&pack_name).display()));
    }
    let mod_dir = mod_dir.map(Path::to_path_buf).unwrap_or_else(|| root.join("mod"));
    let info = stage_member(root, &pack_name, &member, patched, &mod_dir, Some(&root.join("build").join("staged")))?;
    let shown = info.mod_file.strip_prefix(root).unwrap_or(&info.mod_file).to_string_lossy().into_owned();
    Ok(format!("{pack_name} rebuilt with {member}: {} bytes (retail {}) -> {shown}", grouped(info.size as u64), grouped(info.original_size)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_non_grown_tables_and_refreshes_pack_stamps() {
        let retail_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game_data/romfs/gamecmn.pack");
        let Ok(pack_bytes) = std::fs::read(&retail_src) else { return };

        let root = std::env::temp_dir().join("dqxi_modfs_mirror_test");
        let _ = std::fs::remove_dir_all(&root);
        let retail_dir = root.join("game_data").join("romfs");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(&retail_dir).unwrap();
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::write(retail_dir.join("gamecmn.pack"), &pack_bytes).unwrap();

        let pk = Pack::parse(&pack_bytes).unwrap();
        let cat_orig = pk.data(pk.entries.iter().find(|e| e.name == "enemy_category.bxon").unwrap()).to_vec();
        let base_orig = pk.data(pk.entries.iter().find(|e| e.name == "enemy_base.bxon").unwrap()).to_vec();
        let mut cat_mod = cat_orig.clone();
        cat_mod[0x30] ^= 0x01;
        let mut base_mod = base_orig.clone();
        base_mod[0x30] ^= 0x02;

        // Stage non-grown enemy_category.bxon
        stage_member(&root, "gamecmn.pack", "enemy_category.bxon", &cat_mod, &mod_dir, None).unwrap();
        assert_eq!(
            std::fs::read(root.join("build/mod_tables/gamecmn/enemy_category.bxon")).unwrap(),
            cat_mod
        );

        // Stage a second member in the same pack -> must keep enemy_category mirrored AND refresh its stamp
        stage_member(&root, "gamecmn.pack", "enemy_base.bxon", &base_mod, &mod_dir, None).unwrap();
        assert_eq!(
            std::fs::read(root.join("build/mod_tables/gamecmn/enemy_category.bxon")).unwrap(),
            cat_mod
        );
        assert_eq!(
            std::fs::read(root.join("build/mod_tables/gamecmn/enemy_base.bxon")).unwrap(),
            base_mod
        );
        let idx = crate::json::loads(&std::fs::read_to_string(root.join("build/mod_tables/index.json")).unwrap()).unwrap();
        let pack_size = std::fs::metadata(mod_dir.join("romfs/gamecmn.pack")).unwrap().len() as i64;
        for rel in ["gamecmn/enemy_category", "gamecmn/enemy_base"] {
            let entry = idx.get(rel).expect("entry in index");
            assert_eq!(entry.get("size"), Some(&crate::json::Py::Int(pack_size)));
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
