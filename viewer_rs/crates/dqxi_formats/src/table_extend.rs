//! New ids by table growth: port of `tools/table_extend.py` (id spaces, row growth with pointer re-aiming,
//! code.bin count sites, the kill-counter guard, add map / item / monster / chest, the editor's registry).

use crate::paths::Shown;
use crate::codebin::{self, ModCode, BASE};
use crate::json::{dumps_utf8_with_indent, load_file, Py};
use crate::pack::{self, Pack};
use std::path::{Path, PathBuf};

const MARK: &[u8] = b"&&&&";

/// (pack, member) of every table of the map id space.
pub const MAP_TABLES: &[(&str, &str)] = &[
    ("syscmn.pack", "level_map.bxon"),
    ("fieldcmn.pack", "field_level_param.bxon"),
    ("fieldcmn.pack", "jack_map_convert.bxon"),
    ("gamecmn.pack", "gameBGM.bxon"),
    ("gamecmn.pack", "level_BGM_group_ref.bxon"),
    ("ui/common_2d.pack", "ui_map_pack.bxon"),
    ("ui/common_2d.pack", "ui_map_param.bxon"),
    ("ui/common_2way.pack", "ui_map_pack.bxon"),
    ("ui/common_2way.pack", "ui_map_param.bxon"),
    ("ui/common_3d.pack", "ui_map_pack.bxon"),
    ("ui/common_3d.pack", "ui_map_param.bxon"),
];
pub const ITEM_TABLES: &[(&str, &str)] = &[("syscmn.pack", "item.bxon"), ("battlecmn.pack", "battle_item.bxon")];
/// u16 list of item row indices (sort order), one per item
pub const ITEM_ORDER: (&str, &str) = ("syscmn.pack", "item_kana_order.bxon");
pub const MONSTER_TABLES: &[(&str, &str)] = &[
    ("gamecmn.pack", "enemy_base.bxon"),
    ("gamecmn.pack", "enemy_battle.bxon"),
    ("fieldcmn.pack", "enemy_field.bxon"),
    ("battlecmn.pack", "enemy_action_array.bxon"),
    ("battlecmn.pack", "enemy_battleAction.bxon"),
];
pub const RETAIL_MONSTER_COUNT: usize = 1043;
pub const CHEST_TABLES: &[(&str, &str)] = &[("fieldcmn.pack", "fixed_drop_param.bxon")];

/// `export_mod._grown_members`: every table this module can grow.
pub fn grown_members() -> Vec<(&'static str, &'static str)> {
    MAP_TABLES.iter().chain(ITEM_TABLES).chain([&ITEM_ORDER]).chain(MONSTER_TABLES).chain(CHEST_TABLES).copied().collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Lit,
    SubSub,
}
use Kind::{Lit, SubSub};

const MAP_COUNT_SITES: &[(u32, Kind, &str)] = &[
    (0x12094C, SubSub, "Pack_LoadMasterTables: level_map attach"),
    (0x17DBC4, SubSub, "Ui_WorldMap_Setup: ui_map table attach"),
    (0x17DCDC, SubSub, "Ui_WorldMap_Setup: ui_map table attach"),
    (0x240618, SubSub, "Ui_MapWindow_Init: ui_map table attach"),
    (0x242A6C, SubSub, "Ui_MonsterBookWindow_Ctor: ui_map table attach"),
    (0x242B1C, SubSub, "Ui_MonsterBookWindow_Ctor: ui_map table attach"),
    (0x6DB3B8, SubSub, "level_BGM_group_ref attach"),
    (0x6DF0C0, Lit, "field_level_param attach"),
    (0x157BC8, Lit, "map id bound (name handle)"),
    (0x15EEE4, Lit, "RequestChangeFieldBGMEx map id bound"),
    (0x16598C, Lit, "GetAreaID map id bound"),
    (0x17DAEC, Lit, "Ui_WorldMap_Setup map id bound"),
    (0x192BE8, Lit, "map id bound (visited-map list)"),
    (0x241814, Lit, "map icon map id bound"),
    (0x24209C, Lit, "map icon map id bound"),
    (0x2EB490, Lit, "map id bound (current map)"),
    (0x629A24, Lit, "map id bound (visited-map list)"),
    (0x63CC1C, Lit, "level_map row accessor bound"),
    (0x63CC70, Lit, "level_map row accessor bound"),
    (0x63CE30, Lit, "per-map table (+0x9CC) row accessor bound"),
    (0x63E070, Lit, "field_level_param row accessor bound"),
    (0x63E46C, Lit, "per-map table (+0x9CC) row accessor bound"),
    (0x6F6768, Lit, "script GetAreaID map id bound"),
    (0x6FB918, Lit, "script TrgMapJump map id bound"),
    (0x6FE094, Lit, "script LoadInnMapJump map id bound"),
    (0x702CA8, Lit, "script LoadField map id bound"),
    (0x705ACC, Lit, "script SwapBasicRespawnID map id bound"),
];
const ITEM_COUNT_SITES: &[(u32, Kind, &str)] = &[
    (0x120498, Lit, "Pack_LoadMasterTables: item + item_kana_order attach"),
    (0x6E183C, SubSub, "battle_item attach"),
    (0x14F78C, Lit, "AddItemInPlayer bound"),
    (0x154A6C, Lit, "ChangeEquipedItem bound"),
    (0x154F98, Lit, "GetItemNumInParty bound"),
    (0x15614C, Lit, "AutoAddItemInParty bound"),
    (0x158144, Lit, "GetCountEquipedItem bound"),
    (0x159D6C, Lit, "ChangeEquipedAddItem bound"),
    (0x15B940, Lit, "AutoRemoveItemInParty bound"),
    (0x18D054, Lit, "text item argument bound"),
    (0x21BE40, Lit, "Ui_TextArg_NextEntry bound"),
    (0x2BB66C, Lit, "Ui_ItemInfoWindow_Ctor 'no item' value (= count)"),
    (0x2C379C, Lit, "item candidate list loop"),
    (0x2C3924, Lit, "item candidate list loop"),
    (0x2C3B18, Lit, "item candidate list loop"),
    (0x2C3CC8, Lit, "item candidate list loop"),
    (0x2C3E5C, Lit, "item candidate list loop"),
    (0x2C43EC, Lit, "item candidate list loop"),
    (0x2C47AC, Lit, "item candidate list loop"),
    (0x2EB430, Lit, "Ui_EquipRow_Update bound"),
    (0x37D748, Lit, "Ui_RecordDetailWindow_UpdateText bound"),
    (0x61BD54, Lit, "Item_LookupRecord bound"),
    (0x629D44, Lit, "Item_CountStorableItems loop (save mask, <= 2880)"),
    (0x629E58, Lit, "Item_CountOwnedTypesFromBitmask loop (save mask, <= 2880)"),
    (0x63CDD8, Lit, "item row accessor bound"),
    (0x63D96C, Lit, "item_kana_order row accessor bound"),
    (0x642F64, Lit, "Item_CountEquipped bound"),
    (0x64CA6C, Lit, "Item_ValidateAndCompactStorage loop (save mask, <= 2880)"),
    (0x66BEB4, Lit, "Item_IsSiblingRecord bound"),
    (0x6F8A78, Lit, "script IsRecipeItem bound"),
    (0x6FA528, Lit, "script GetNeedBoushiTicketNum bound"),
    (0x6FACA8, Lit, "script GetCountEquipedItem bound"),
    (0x6FAEA8, Lit, "script GetItemNumInParty bound"),
    (0x6FF86C, Lit, "script AutoAddItemInParty bound"),
    (0x700830, Lit, "script SetMessageArgItemName bound"),
    (0x7034F0, Lit, "script AddItemInPlayer bound"),
    (0x7036D4, Lit, "script ChangeEquipedItem bound"),
];
const ITEM_SAVE_LIMIT: u32 = 2880;
const CAPPED_SITES: &[(u32, u32)] = &[(0x629D44, ITEM_SAVE_LIMIT), (0x629E58, ITEM_SAVE_LIMIT), (0x64CA6C, ITEM_SAVE_LIMIT)];
const MONSTER_COUNT_SITES: &[(u32, Kind, &str)] = &[
    (0x6D9F78, Lit, "enemy_base + enemy_battle attach"),
    (0x6DE750, SubSub, "enemy_field attach"),
    (0x6E0B5C, Lit, "enemy_battleAction + enemy_action_array attach"),
    (0x64F33C, Lit, "Battle_Encounter_BuildConditions: monster id bound"),
    (0x2AB3C8, Lit, "Model_SetupPartsFromTable: monster id bound"),
    (0x2AB474, Lit, "Model_SetupPartsFromTable: part id bound"),
];
const KILL_INCREMENT: u32 = 0x612A94;
const KILL_CALLER: u32 = 0x20B0D8;
const KILL_GUARD: u32 = 0x724360;
const CHEST_COUNT_SITES: &[(u32, Kind, &str)] = &[
    (0x6125F0, Lit, "set chest-opened bit bound"),
    (0x66B3B0, Lit, "test chest-opened bit bound"),
    (0x63DCE8, Lit, "fixed_drop_param row accessor bound"),
    (0x6DF44C, SubSub, "fixed_drop_param attach (the table is dropped unless its row count matches)"),
];
const CHEST_SAVE_LIMIT: u32 = 800;

/// Every instruction and value that new entries can change.
pub(crate) fn places() -> Vec<u32> {
    let of = [MAP_COUNT_SITES, ITEM_COUNT_SITES, MONSTER_COUNT_SITES, CHEST_COUNT_SITES].into_iter().flatten().map(|s| s.0);
    of.chain(CAPPED_SITES.iter().map(|s| s.0)).chain([KILL_INCREMENT, KILL_CALLER]).collect()
}

fn space(name: &str) -> (u32, &'static [(u32, Kind, &'static str)]) {
    match name {
        "map" => (1454, MAP_COUNT_SITES),
        "chest" => (774, CHEST_COUNT_SITES),
        "item" => (2875, ITEM_COUNT_SITES),
        _ => (1043, MONSTER_COUNT_SITES),
    }
}

// ------------------------------------------------------------------------------------ BXON tables

fn u32at(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}
fn put32(d: &mut [u8], o: usize, v: u32) {
    d[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn find(h: &[u8], n: &[u8], from: usize) -> Option<usize> {
    h.get(from..)?.windows(n.len()).position(|w| w == n).map(|i| i + from)
}

/// (row count, row size, array offset, array end) of the root array.
pub fn geometry(data: &[u8]) -> Result<(usize, usize, usize, usize), String> {
    if data.len() < 0x28 || &data[..4] != b"BXON" {
        return Err("not a BXON file".into());
    }
    let count = u32at(data, 0x20) as usize;
    let root = 0x24 + u32at(data, 0x24) as usize;
    let end = find(data, MARK, root).unwrap_or(data.len());
    if count == 0 || (end - root) % count != 0 {
        return Err("root array is not count x row size".into());
    }
    Ok((count, (end - root) / count, root, end))
}

/// Row offsets that hold self-relative pointers: every non-zero value lands behind the array.
pub fn pointer_fields(data: &[u8]) -> Result<Vec<usize>, String> {
    let (count, size, root, end) = geometry(data)?;
    let mut out = vec![];
    let mut off = 0;
    while off + 3 < size {
        let (mut hits, mut ok) = (0, true);
        for r in 0..count {
            let p = root + r * size + off;
            let v = u32at(data, p);
            if v == 0 {
                continue;
            }
            let t = (p as u32).wrapping_add(v) as usize;
            if !(end <= t && t < data.len()) {
                ok = false;
                break;
            }
            hits += 1;
        }
        if ok && hits > 0 {
            out.push(off);
        }
        off += 4;
    }
    Ok(out)
}

fn target_bytes(buf: &[u8], pos: usize, off: usize) -> Option<Vec<u8>> {
    let v = u32at(buf, pos + off);
    if v == 0 {
        return None;
    }
    let t = ((pos + off) as u32).wrapping_add(v) as usize;
    let n = find(buf, MARK, t).unwrap_or(buf.len());
    Some(buf.get(t..n.max(t)).unwrap_or(&[]).to_vec())
}

/// `_check`: every retail row and every new row reaches the same bytes as before / as its donor.
fn check_growth(old: &[u8], new: &[u8], ptrs: &[usize], source_row: usize, rows: usize) -> Result<(), String> {
    let (count, size, root, _) = geometry(old)?;
    let (n2, s2, r2, _) = geometry(new)?;
    if (n2, s2, r2) != (count + rows, size, root) {
        return Err("geometry".into());
    }
    for r in (0..count).chain(count..count + rows) {
        let o = root + (if r < count { r } else { source_row }) * size;
        let p = r2 + r * size;
        for off in 0..size {
            if ptrs.iter().any(|&q| q <= off && off < q + 4) {
                continue;
            }
            if old[o + off] != new[p + off] {
                return Err(format!("row {r} byte {off}"));
            }
        }
        for &q in ptrs {
            if target_bytes(old, o, q) != target_bytes(new, p, q) {
                return Err(format!("row {r} pointer +{q}"));
            }
        }
    }
    Ok(())
}

/// `append_rows`: `rows` copies of `source_row` appended to the root array; everything behind the array
/// moves, pointers in the rows are rewritten.
pub fn append_rows(data: &[u8], source_row: usize, rows: usize) -> Result<Vec<u8>, String> {
    let (count, size, root, end) = geometry(data)?;
    let delta = rows * size;
    if end < data.len() && delta % 4 != 0 {
        return Err("a table with blocks behind its rows needs a 4-byte multiple growth".into());
    }
    let ptrs = if end < data.len() { pointer_fields(data)? } else { vec![] };
    let mut out = data[..end].to_vec();
    let fix = |buf: &mut Vec<u8>, old_pos: usize, new_pos: usize| {
        for &off in &ptrs {
            let v = u32at(data, old_pos + off);
            if v != 0 {
                let mut t = ((old_pos + off) as u32).wrapping_add(v) as usize;
                if t >= end {
                    t += delta;
                }
                put32(buf, new_pos + off, (t as u32).wrapping_sub((new_pos + off) as u32));
            }
        }
    };
    for r in 0..count {
        fix(&mut out, root + r * size, root + r * size);
    }
    let src = root + source_row * size;
    for _ in 0..rows {
        let pos = out.len();
        out.extend_from_slice(&data[src..src + size]);
        fix(&mut out, src, pos);
    }
    out.extend_from_slice(&data[end..]);
    put32(&mut out, 0x20, (count + rows) as u32);
    check_growth(data, &out, &ptrs, source_row, rows)?;
    Ok(out)
}

fn check_truncate(old: &[u8], new: &[u8], ptrs: &[usize], new_count: usize) -> Result<(), String> {
    let (_, size, root, _) = geometry(old)?;
    let (n2, s2, r2, _) = geometry(new)?;
    if (n2, s2, r2) != (new_count, size, root) {
        return Err("truncate geometry".into());
    }
    for r in 0..new_count {
        let o = root + r * size;
        let p = r2 + r * size;
        for off in 0..size {
            if ptrs.iter().any(|&q| q <= off && off < q + 4) {
                continue;
            }
            if old[o + off] != new[p + off] {
                return Err(format!("truncate row {r} byte {off}"));
            }
        }
        for &q in ptrs {
            if target_bytes(old, o, q) != target_bytes(new, p, q) {
                return Err(format!("truncate row {r} pointer +{q}"));
            }
        }
    }
    Ok(())
}

/// `truncate_rows`: inverse of [`append_rows`], shrinking the root array down to `new_count` rows
/// and re-aiming all self-relative pointers in the kept rows.
pub fn truncate_rows(data: &[u8], new_count: usize) -> Result<Vec<u8>, String> {
    let (count, size, root, end) = geometry(data)?;
    if new_count == 0 || new_count > count {
        return Err(format!("invalid truncate count {new_count} for {count}-row table"));
    }
    if new_count == count {
        return Ok(data.to_vec());
    }
    let delta = (count - new_count) * size;
    if end < data.len() && delta % 4 != 0 {
        return Err("a table with blocks behind its rows needs a 4-byte multiple shrink".into());
    }
    let ptrs = if end < data.len() { pointer_fields(data)? } else { vec![] };
    let new_end = root + new_count * size;
    let mut out = data[..new_end].to_vec();
    for r in 0..new_count {
        let pos = root + r * size;
        for &off in &ptrs {
            let v = u32at(data, pos + off);
            if v != 0 {
                let mut t = ((pos + off) as u32).wrapping_add(v) as usize;
                if t >= end {
                    t = t.checked_sub(delta).ok_or("pointer target underflow")?;
                }
                put32(&mut out, pos + off, (t as u32).wrapping_sub((pos + off) as u32));
            }
        }
    }
    out.extend_from_slice(&data[end..]);
    put32(&mut out, 0x20, new_count as u32);
    check_truncate(data, &out, &ptrs, new_count)?;
    Ok(out)
}

/// True if row `row > 0` in an `enemy_base.bxon` points directly to row 0's name target ("King slime").
fn is_enemy_base_placeholder(data: &[u8], row: usize) -> bool {
    let Ok((count, size, root, _)) = geometry(data) else { return false };
    if row == 0 || row >= count || size < 4 {
        return false;
    }
    let v0 = u32at(data, root);
    let vr = u32at(data, root + row * size);
    if v0 == 0 || vr == 0 {
        return false;
    }
    let t0 = (root as u32).wrapping_add(v0);
    let tr = ((root + row * size) as u32).wrapping_add(vr);
    t0 == tr
}

/// All retail placeholder rows (`1..1043`) in `game_data/packs/gamecmn/enemy_base.bxon`.
pub fn retail_monster_placeholders(root: &Path) -> Vec<usize> {
    let path = root.join("game_data").join("packs").join("gamecmn").join("enemy_base.bxon");
    let data = std::fs::read(&path).ok().or_else(|| {
        let p = Pack::parse(&std::fs::read(root.join("game_data").join("romfs").join("gamecmn.pack")).ok()?).ok()?;
        p.entries.iter().find(|e| e.name == "enemy_base.bxon").map(|e| p.data(e).to_vec())
    });
    let Some(data) = data else { return Vec::new() };
    let Ok((count, _, _, _)) = geometry(&data) else { return Vec::new() };
    (1..count).filter(|&r| is_enemy_base_placeholder(&data, r)).collect()
}

/// Restore row `row < retail_count` in `mod_data` back to its exact retail bytes & pointer targets.
fn restore_retail_row(mod_data: &[u8], retail_data: &[u8], row: usize) -> Result<Vec<u8>, String> {
    let (m_cnt, m_sz, m_root, m_end) = geometry(mod_data)?;
    let (r_cnt, r_sz, r_root, r_end) = geometry(retail_data)?;
    if m_sz != r_sz || m_root != r_root || row >= r_cnt || row >= m_cnt {
        return Err("table geometry mismatch while restoring retail row".into());
    }
    let delta = m_end.checked_sub(r_end).ok_or("mod table shorter than retail")?;
    let ptrs = if r_end < retail_data.len() { pointer_fields(retail_data)? } else { vec![] };
    let mut out = mod_data.to_vec();
    let m_pos = m_root + row * m_sz;
    let r_pos = r_root + row * r_sz;
    out[m_pos..m_pos + m_sz].copy_from_slice(&retail_data[r_pos..r_pos + r_sz]);
    for &off in &ptrs {
        let v = u32at(retail_data, r_pos + off);
        if v != 0 {
            let t = (((r_pos + off) as u32).wrapping_add(v) as usize) + delta;
            if t >= out.len() {
                return Err(format!("restored pointer +{off} out of bounds"));
            }
            put32(&mut out, m_pos + off, (t as u32).wrapping_sub((m_pos + off) as u32));
        }
    }
    Ok(out)
}

/// Turn a middle custom row (`>= RETAIL_MONSTER_COUNT`) in `enemy_base.bxon` into an empty placeholder
/// slot without changing the table's row count or shifting higher custom IDs.
fn clear_custom_base_row(mod_base: &[u8], retail_base: &[u8], row: usize) -> Result<Vec<u8>, String> {
    let (m_cnt, m_sz, m_root, _) = geometry(mod_base)?;
    let (r_cnt, r_sz, r_root, _) = geometry(retail_base)?;
    if m_sz != r_sz || row >= m_cnt {
        return Err("enemy_base geometry mismatch".into());
    }
    let ph = (1..r_cnt)
        .find(|&r| is_enemy_base_placeholder(retail_base, r))
        .ok_or("no retail placeholder template row found in enemy_base")?;
    let mut out = mod_base.to_vec();
    let m_pos = m_root + row * m_sz;
    let r_pos = r_root + ph * r_sz;
    out[m_pos..m_pos + m_sz].copy_from_slice(&retail_base[r_pos..r_pos + r_sz]);
    let t0 = (m_root as u32).wrapping_add(u32at(mod_base, m_root)) as usize;
    set_pointer(&mut out, m_pos, t0);
    // Retail placeholder rows have 0 for the remaining pointer fields (+4, +16)
    for off in [4usize, 16usize] {
        if off + 4 <= m_sz {
            put32(&mut out, m_pos + off, 0);
        }
    }
    Ok(out)
}

/// `add_string`: a `&&&&`-marked string block; returns (data, offset of the string).
pub(crate) fn add_string(data: &[u8], text: &str, utf16: bool) -> (Vec<u8>, usize) {
    let mut out = data.to_vec();
    while out.len() % 4 != 0 {
        out.push(b'@');
    }
    out.extend_from_slice(MARK);
    let at = out.len();
    if utf16 {
        for u in text.encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    } else {
        out.extend_from_slice(text.as_bytes());
        out.push(0);
    }
    (out, at)
}

pub(crate) fn set_pointer(data: &mut [u8], field: usize, target: usize) {
    put32(data, field, (target as u32).wrapping_sub(field as u32));
}

pub(crate) fn row_of_name(level_map: &[u8], name: &str) -> Result<usize, String> {
    let (count, size, root, _) = geometry(level_map)?;
    for r in 0..count {
        let p = root + r * size;
        let t = (p as u32).wrapping_add(u32at(level_map, p)) as usize;
        let s = level_map.get(t..(t + 16).min(level_map.len())).unwrap_or(&[]);
        if s.split(|&b| b == 0).next() == Some(name.as_bytes()) {
            return Ok(r);
        }
    }
    Err(format!("KeyError: '{name}'"))
}

// ------------------------------------------------------------------------------------ code

fn arm_imm(value: u32) -> Option<u32> {
    (0..16u32).find(|&r| value.rotate_left(2 * r) < 256).map(|r| (r << 8) | value.rotate_left(2 * r))
}
fn imm_value(field: u32) -> u32 {
    (field & 0xFF).rotate_right(2 * ((field >> 8) & 0xF))
}
/// value = a + b with both ARM immediates (a as large as possible).
fn split(value: u32) -> Result<(u32, u32), String> {
    let mut cands: Vec<u32> = (0..32).step_by(2).map(|s| value & !((1u64 << s) - 1) as u32).collect();
    cands.sort_unstable_by(|a, b| b.cmp(a));
    cands.dedup();
    cands
        .into_iter()
        .find(|&a| arm_imm(a).is_some() && arm_imm(value - a).is_some())
        .map(|a| (a, value - a))
        .ok_or_else(|| format!("{value} cannot be split into two ARM immediates"))
}

fn word(code: &[u8], addr: u32) -> u32 {
    u32at(code, (addr - BASE) as usize)
}

fn site_count(code: &[u8], addr: u32, kind: Kind) -> Result<u32, String> {
    let w = word(code, addr);
    if kind == Lit {
        if w & 0x0F7F_0000 != 0x051F_0000 {
            return Err(format!("{addr:#x}: not an ldr [pc] ({w:#010x})"));
        }
        let imm = w & 0xFFF;
        let pool = if w & 0x0080_0000 != 0 { addr + 8 + imm } else { addr + 8 - imm };
        return Ok(word(code, pool));
    }
    let prev = word(code, addr - 4);
    if prev & 0x0FF0_0000 != 0x0240_0000 || w & 0x0FF0_0000 != 0x0250_0000 {
        return Err(format!("{addr:#x}: not a sub/subs pair ({prev:#010x} {w:#010x})"));
    }
    Ok(imm_value(prev & 0xFFF) + imm_value(w & 0xFFF))
}

/// `patch_count`: every count site of `space` set to `new_count`.
pub fn patch_count(code: &[u8], space_name: &str, new_count: u32) -> Result<(Vec<u8>, Vec<String>), String> {
    let (retail, sites) = space(space_name);
    let mut out = code.to_vec();
    let mut log = vec![];
    for &(addr, kind, what) in sites {
        let want = CAPPED_SITES.iter().find(|(a, _)| *a == addr).map(|(_, c)| new_count.min(*c)).unwrap_or(new_count);
        let now = site_count(&out, addr, kind)?;
        if !(retail <= now && now < retail + 4096) {
            return Err(format!("{addr:#x}: holds {now}, not a {space_name} count"));
        }
        let o = (addr - BASE) as usize;
        if kind == Lit {
            let w = u32at(&out, o);
            let imm = w & 0xFFF;
            let pool = if w & 0x0080_0000 != 0 { addr + 8 + imm } else { addr + 8 - imm };
            put32(&mut out, (pool - BASE) as usize, want);
            log.push(format!("{addr:#x} lit @{pool:#x} {now} -> {want}  ({what})"));
        } else {
            let (prev, w) = (u32at(&out, o - 4), u32at(&out, o));
            let (a, b) = split(want)?;
            put32(&mut out, o - 4, (prev & !0xFFF) | arm_imm(a).unwrap());
            put32(&mut out, o, (w & !0xFFF) | arm_imm(b).unwrap());
            log.push(format!("{addr:#x} sub #{a:#x} / subs #{b:#x}  ({what})"));
        }
    }
    Ok((out, log))
}

/// `code` for tables with these numbers of rows, with all that new rows need there.
pub(crate) fn grown_code(code: &[u8], counts: &[(&str, u32)]) -> Result<Vec<u8>, String> {
    let mut out = code.to_vec();
    for &(name, count) in counts {
        out = patch_count(&out, name, count)?.0;
        let extra = match name {
            "item" => item_extra(count),
            "chest" => chest_extra(count),
            "monster" => Some(install_kill_guard as Extra),
            _ => None,
        };
        if let Some(f) = extra {
            out = f(&out)?.0;
        }
    }
    Ok(out)
}

fn branch(at: u32, target: u32, link: bool) -> u32 {
    (if link { 0xEB00_0000 } else { 0xEA00_0000 }) | ((target.wrapping_sub(at + 8) >> 2) & 0xFF_FFFF)
}

fn kill_stub(at: u32) -> Vec<u8> {
    let stub = [0xE59F_2008, 0xE151_0002, 0x212F_FF1E, branch(at + 12, KILL_INCREMENT, false), space("monster").0];
    stub.iter().flat_map(|w: &u32| w.to_le_bytes()).collect()
}

/// Where the guard goes: its usual place, or the end of the code when the game version's patch uses that.
const KILL_GUARDS: [u32; 2] = [KILL_GUARD, crate::save_ext::TIGHT_GUARD];

/// `install_kill_guard`: skip the save's kill counter for monster ids >= 1,043.
pub fn install_kill_guard(code: &[u8]) -> Result<(Vec<u8>, String), String> {
    let mut out = code.to_vec();
    let call = word(&out, KILL_CALLER);
    if let Some(at) = KILL_GUARDS.into_iter().find(|&g| call == branch(KILL_CALLER, g, true)) {
        return Ok((out, format!("kill counter guard already at {at:#x}")));
    }
    if call != branch(KILL_CALLER, KILL_INCREMENT, true) {
        return Err(format!("{KILL_CALLER:#x} is not the kill-counter call"));
    }
    let slot = |g: u32| (g - BASE) as usize..(g - BASE) as usize + 20;
    let at = KILL_GUARDS
        .into_iter()
        .find(|&g| code[slot(g)].iter().all(|&b| b == 0) || code[slot(g)] == kill_stub(g)[..])
        .ok_or("this game version's patch leaves no room in the game code for the kill counter guard new monsters need")?;
    out[slot(at)].copy_from_slice(&kill_stub(at));
    put32(&mut out, (KILL_CALLER - BASE) as usize, branch(KILL_CALLER, at, true));
    Ok((out, format!("kill counter guard at {at:#x}, call {KILL_CALLER:#x} redirected")))
}

/// `uninstall_kill_guard`: restore the kill-counter call and zero the guard when monster count returns to retail.
pub fn uninstall_kill_guard(code: &[u8]) -> Result<(Vec<u8>, String), String> {
    let mut out = code.to_vec();
    let call = word(&out, KILL_CALLER);
    let mut from = KILL_GUARD;
    for at in KILL_GUARDS {
        let o = (at - BASE) as usize;
        if call == branch(KILL_CALLER, at, true) {
            put32(&mut out, (KILL_CALLER - BASE) as usize, branch(KILL_CALLER, KILL_INCREMENT, true));
            from = at;
        }
        if out[o..o + 20] == kill_stub(at)[..] {
            out[o..o + 20].fill(0);
        }
    }
    Ok((out, format!("kill counter guard removed from {from:#x}")))
}

type Extra = fn(&[u8]) -> Result<(Vec<u8>, String), String>;

fn save_ext_extra(code: &[u8]) -> Result<(Vec<u8>, String), String> {
    let (c, log) = crate::save_ext::install(code)?;
    Ok((c, log.last().cloned().unwrap_or_default()))
}

// ------------------------------------------------------------------------------------ helpers

/// The table-growth context: project root and the mod folder it writes.
pub struct Ctx {
    pub root: PathBuf,
    pub mod_dir: PathBuf,
    pub work: PathBuf,
}

impl Ctx {
    pub fn new(root: &Path, mod_dir: &Path, work: Option<&Path>) -> Ctx {
        Ctx { root: root.into(), mod_dir: mod_dir.into(), work: work.map(Path::to_path_buf).unwrap_or_else(|| root.join("build").join("table_extend")) }
    }

    fn member(&self, pack_rel: &str, m: &str) -> Result<Vec<u8>, String> {
        let mod_pack = self.mod_dir.join("romfs").join(pack_rel);
        let src = if mod_pack.is_file() { mod_pack } else { self.root.join("game_data").join("romfs").join(pack_rel) };
        let p = Pack::parse(&std::fs::read(&src).map_err(|e| format!("{}: {e}", src.shown()))?)?;
        p.entries.iter().find(|e| e.name == m).map(|e| p.data(e).to_vec()).ok_or_else(|| format!("{pack_rel} has no {m}"))
    }

    fn retail_member(&self, pack_rel: &str, m: &str) -> Result<Vec<u8>, String> {
        let src = self.root.join("game_data").join("romfs").join(pack_rel);
        let p = Pack::parse(&std::fs::read(&src).map_err(|e| format!("{}: {e}", src.shown()))?)?;
        p.entries.iter().find(|e| e.name == m).map(|e| p.data(e).to_vec()).ok_or_else(|| format!("{pack_rel} has no {m}"))
    }

    fn stage(&self, pack_rel: &str, m: &str, data: &[u8]) -> Result<(), String> {
        let f = self.work.join(pack_rel.replace('/', "_")).join(m);
        std::fs::create_dir_all(f.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&f, data).map_err(|e| e.to_string())?;
        crate::modfs::stage_member(&self.root, pack_rel, m, data, &self.mod_dir, Some(&self.work.join("staged")))?;
        Ok(())
    }

    fn stage_allow_shrink(&self, pack_rel: &str, m: &str, data: &[u8]) -> Result<(), String> {
        let f = self.work.join(pack_rel.replace('/', "_")).join(m);
        std::fs::create_dir_all(f.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&f, data).map_err(|e| e.to_string())?;
        crate::modfs::stage_member_allow_shrink(&self.root, pack_rel, m, data, &self.mod_dir, Some(&self.work.join("staged")))?;
        Ok(())
    }

    fn stage_all_allow_shrink(&self, tables: &[(String, Vec<u8>)]) -> Result<(), String> {
        for (key, data) in tables {
            let (p, m) = key.split_once(':').unwrap();
            self.stage_allow_shrink(p, m, data)?;
        }
        Ok(())
    }

    /// `_grow_space`: one copy of `donor_row` appended to every table (all must have the same count).
    fn grow_space(&self, tables: &[(&str, &str)], donor_row: usize) -> Result<(usize, Vec<(String, Vec<u8>)>, Vec<String>), String> {
        let (mut grown, mut log, mut count) = (vec![], vec![], None);
        for (pack_rel, m) in tables {
            let data = self.member(pack_rel, m)?;
            let n = geometry(&data)?.0;
            match count {
                None => count = Some(n),
                Some(c) if c != n => return Err(format!("{pack_rel}:{m} has {n} rows, expected {c}")),
                _ => {}
            }
            let g = append_rows(&data, donor_row, 1)?;
            log.push(format!("{pack_rel}:{m} {} -> {} B", data.len(), g.len()));
            grown.push((format!("{pack_rel}:{m}"), g));
        }
        Ok((count.unwrap_or(0), grown, log))
    }

    fn stage_all(&self, grown: &[(String, Vec<u8>)]) -> Result<(), String> {
        for (key, data) in grown {
            let (p, m) = key.split_once(':').unwrap();
            self.stage(p, m, data)?;
        }
        Ok(())
    }

    fn patch_code(&self, code_in: Option<&Path>, space_name: &str, count: u32, extra: Option<Extra>) -> Result<Py, String> {
        let Some(code_in) = code_in else { return Ok(Py::Null) };
        let code = std::fs::read(code_in).map_err(|e| e.to_string())?;
        let (mut code, mut log) = patch_count(&code, space_name, count)?;
        if let Some(f) = extra {
            let (c, line) = f(&code)?;
            code = c;
            log.push(line);
        }
        let target = self.mod_dir.join("code").join("code.bin");
        std::fs::create_dir_all(target.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&target, &code).map_err(|e| e.to_string())?;
        Ok(strs(&log))
    }

    fn get<'a>(grown: &'a mut [(String, Vec<u8>)], key: &str) -> &'a mut Vec<u8> {
        &mut grown.iter_mut().find(|(k, _)| k == key).unwrap().1
    }

    /// `add_map`: `name` gets a NEW map id (the next after the retail 1,454 or the mod's last one).
    pub fn add_map(&self, donor: &str, name: &str, code_in: Option<&Path>) -> Result<Py, String> {
        if name.chars().count() != 9 {
            return Err("level names are 9 characters (like b002_105a)".into());
        }
        let donor_row = row_of_name(&self.member("syscmn.pack", "level_map.bxon")?, donor)?;
        let (new_id, mut grown, log) = self.grow_space(MAP_TABLES, donor_row)?;
        let lm = Self::get(&mut grown, "syscmn.pack:level_map.bxon");
        let (mut l2, at) = add_string(lm, name, false);
        let (_, size, root, _) = geometry(&l2)?;
        set_pointer(&mut l2, root + new_id * size, at);
        // it shows the 2D map of the level it is made from; without this it is black in 2D
        let shown = root + new_id * size + 0x0E;
        if l2[shown..shown + 2] == [0xFF, 0xFF] && self.root.join(format!("game_data/romfs/2d/bg/{donor}.pack")).is_file() {
            l2[shown..shown + 2].copy_from_slice(&(donor_row as u16).to_le_bytes());
        }
        *lm = l2;
        self.stage_all(&grown)?;
        let mut files = vec![];
        let romfs = self.root.join("game_data").join("romfs");
        for (rel, rename) in [
            (format!("level3d/{donor}.pack"), false),
            (format!("level2d/{donor}.pack"), false),
            (format!("3d/bg/{donor}.pack"), true),
            (format!("ui/map/{donor}_3d.pack"), true),
            (format!("ui/map/{donor}_2d.pack"), true),
        ] {
            let src = romfs.join(&rel);
            if !src.is_file() {
                continue;
            }
            let mut data = std::fs::read(&src).map_err(|e| e.to_string())?;
            if rename {
                data = pack::rename_members(&data, donor, name)?;
            }
            let t = self.mod_dir.join("romfs").join(rel.replace(donor, name));
            std::fs::create_dir_all(t.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(&t, &data).map_err(|e| e.to_string())?;
            files.push(Py::Str(win(t.strip_prefix(&self.mod_dir).unwrap_or(&t))));
        }
        let mut rep = Py::dict();
        rep.set("donor", donor).set("donor_row", donor_row).set("name", name).set("map_id", new_id).set("tables", strs(&log)).set("files", Py::List(files));
        rep.set("code_sites", self.patch_code(code_in, "map", new_id as u32 + 1, None)?);
        Ok(rep)
    }

    /// `add_item`: a NEW item row (copy of `donor_row` with its own name and a fresh id).
    pub fn add_item(&self, donor_row: usize, name: &str, code_in: Option<&Path>) -> Result<Py, String> {
        let (new_row, mut grown, mut log) = self.grow_space(ITEM_TABLES, donor_row)?;
        if new_row as u32 + 1 > crate::save_ext::CAPACITY {
            return Err(format!("item {new_row} would not fit the save extension's {}-bit arrays", crate::save_ext::CAPACITY));
        }
        let item = Self::get(&mut grown, "syscmn.pack:item.bxon");
        let (mut it, at) = add_string(item, name, true);
        let (_, size, root, _) = geometry(&it)?;
        set_pointer(&mut it, root + new_row * size, at);
        let schemas = crate::table::Schemas::load(&self.root)?;
        let mut t = crate::table::Table::new(&schemas, "syscmn/item.json", it)?;
        let fid = t.field("id")?.clone();
        let mut fresh = i64::MIN;
        for r in 0..t.len() {
            fresh = fresh.max(t.read(r, &fid)?.as_i64());
        }
        fresh += 1;
        t.write(new_row, &fid, &crate::table::Val::Int(fresh))?;
        // a forged "+2" takes its name from the entry two rows before it, which has nothing to do with the new one
        let level = t.field("upgrade_level")?.clone();
        t.write(new_row, &level, &crate::table::Val::Int(0))?;
        *item = t.raw;
        let mut order = self.member(ITEM_ORDER.0, ITEM_ORDER.1)?;
        if u32at(&order, 0x20) as usize != new_row {
            return Err("item_kana_order count does not match the item table".into());
        }
        order.extend_from_slice(&(new_row as u16).to_le_bytes());
        put32(&mut order, 0x20, new_row as u32 + 1);
        let key = format!("{}:{}", ITEM_ORDER.0, ITEM_ORDER.1);
        log.push(format!("{key} +1 index"));
        grown.push((key, order));
        self.stage_all(&grown)?;
        let mut rep = Py::dict();
        rep.set("donor_row", donor_row).set("name", name).set("item_row", new_row).set("id", fresh).set("tables", strs(&log));
        rep.set("code_sites", self.patch_code(code_in, "item", new_row as u32 + 1, item_extra(new_row as u32 + 1))?);
        Ok(rep)
    }

    /// `add_chest`: a NEW fixed_drop_param row with its own "opened" bit.
    pub fn add_chest(&self, item_row: u32, count: u32, code_in: Option<&Path>, gold: u32, coins: u32) -> Result<Py, String> {
        let (new_row, mut grown, log) = self.grow_space(CHEST_TABLES, 0)?;
        if new_row as u32 + 1 > crate::save_ext::TREASURE_CAPACITY {
            return Err(format!("chest {new_row} would not fit the save extension's {} chest bits", crate::save_ext::TREASURE_CAPACITY));
        }
        let d = Self::get(&mut grown, "fieldcmn.pack:fixed_drop_param.bxon");
        let (_, size, root, _) = geometry(d)?;
        let o = root + new_row * size;
        for (i, v) in [item_row & 0xFFFF, count, gold, coins].iter().enumerate() {
            d[o + 2 * i..o + 2 * i + 2].copy_from_slice(&(*v as u16).to_le_bytes());
        }
        self.stage_all(&grown)?;
        let mut rep = Py::dict();
        rep.set("chest_row", new_row).set("item_row", item_row).set("count", count).set("gold", gold).set("coins", coins).set("tables", strs(&log));
        rep.set("code_sites", self.patch_code(code_in, "chest", new_row as u32 + 1, chest_extra(new_row as u32 + 1))?);
        Ok(rep)
    }

    /// `add_monster`: a NEW monster row (copy of `donor_row` with its own name); no monster-book entry.
    pub fn add_monster(&self, donor_row: usize, name: &str, code_in: Option<&Path>) -> Result<Py, String> {
        let (new_row, mut grown, log) = self.grow_space(MONSTER_TABLES, donor_row)?;
        let base = Self::get(&mut grown, "gamecmn.pack:enemy_base.bxon");
        let (mut b, at) = add_string(base, name, true);
        let (_, size, root, _) = geometry(&b)?;
        set_pointer(&mut b, root + new_row * size, at);
        *base = b;
        self.stage_all(&grown)?;
        let mut rep = Py::dict();
        rep.set("donor_row", donor_row).set("name", name).set("monster_row", new_row).set("tables", strs(&log));
        rep.set("code_sites", self.patch_code(code_in, "monster", new_row as u32 + 1, Some(install_kill_guard))?);
        Ok(rep)
    }
}

fn item_extra(count: u32) -> Option<Extra> {
    (count > ITEM_SAVE_LIMIT).then_some(save_ext_extra as Extra)
}
fn chest_extra(count: u32) -> Option<Extra> {
    (count > CHEST_SAVE_LIMIT).then_some(save_ext_extra as Extra)
}

fn strs(v: &[String]) -> Py {
    Py::List(v.iter().map(|s| Py::Str(s.clone())).collect())
}

fn win(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    if cfg!(windows) { s.replace('/', "\\") } else { s }
}

// ------------------------------------------------------------------------------------ the editor's mod

fn registry_path(root: &Path) -> PathBuf {
    root.join("editor_projects").join("new_ids.json")
}

/// `registry()`: editor_projects/new_ids.json with maps / items / monsters / chests lists.
pub fn registry(root: &Path) -> Py {
    let mut doc = match load_file(&registry_path(root)) {
        Ok(d @ Py::Dict(_)) => d,
        _ => Py::dict(),
    };
    for k in ["maps", "items", "monsters", "chests"] {
        if doc.get(k).is_none() {
            doc.set(k, Py::List(vec![]));
        }
    }
    doc
}

pub(crate) fn save_registry(root: &Path, doc: &Py) -> Result<(), String> {
    let p = registry_path(root);
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    crate::extract::write_text(&p, &dumps_utf8_with_indent(doc, 1)).map_err(|e| e.to_string())
}

fn push(doc: &mut Py, key: &str, entry: Py) {
    if let Py::Dict(items) = doc
        && let Some((_, Py::List(l))) = items.iter_mut().find(|(k, _)| k == key) {
            l.push(entry);
        }
}

fn remove_row_entry(doc: &mut Py, key: &str, row: usize) {
    if let Py::Dict(items) = doc
        && let Some((_, Py::List(l))) = items.iter_mut().find(|(k, _)| k == key)
    {
        l.retain(|e| e.get("row").and_then(Py::as_int) != Some(row as i64));
    }
}

/// The new items and monsters of a mod that was put together: (space, row, name, made from).
/// `levels`: entries of levels that came in, and the names of those that are gone.
pub(crate) fn register(root: &Path, all: &[(&str, usize, String, usize)], levels: (Vec<Py>, &[String])) -> Result<(), String> {
    let mut doc = registry(root);
    let before = dumps_utf8_with_indent(&doc, 1);
    for (space, key) in [("item", "items"), ("monster", "monsters")] {
        let old: Vec<Py> = doc.get(key).and_then(Py::as_list).map(|l| l.to_vec()).unwrap_or_default();
        let retail = space_count(space) as i64;
        // rows of the game that were taken over stay in the list
        let mut list: Vec<Py> = old.iter().filter(|e| e.get("row").and_then(Py::as_int).is_some_and(|r| r < retail)).cloned().collect();
        for (_, row, name, from) in all.iter().filter(|a| a.0 == space) {
            let same = old.iter().find(|e| e.get("row").and_then(Py::as_int) == Some(*row as i64) && (name.is_empty() || matches!(e.get("name"), Some(Py::Str(n)) if n == name)));
            list.push(same.cloned().unwrap_or_else(|| {
                let mut e = Py::dict();
                e.set("row", *row).set("name", name.as_str()).set("donor_row", *from);
                e
            }));
        }
        doc.set(key, Py::List(list));
    }
    let old = |key: &str| doc.get(key).and_then(Py::as_list).map(|l| l.to_vec()).unwrap_or_default();
    let mut maps = old("maps");
    maps.retain(|e| !e.get("name").and_then(Py::as_str).is_some_and(|n| levels.1.iter().any(|g| g == n)));
    maps.extend(levels.0);
    let chest = Ctx::new(root, &root.join("mod"), None).member(CHEST_TABLES[0].0, CHEST_TABLES[0].1);
    let (retail, mut chests) = (space_count("chest") as usize, old("chests"));
    if let Ok((n, size, at, _)) = chest.as_ref().map_err(String::clone).and_then(|d| geometry(d)) {
        let d = chest.unwrap_or_default();
        chests.retain(|e| e.get("row").and_then(Py::as_int).is_some_and(|r| r < retail as i64));
        for row in retail..n {
            let v = |i: usize| u16::from_le_bytes([d[at + row * size + 2 * i], d[at + row * size + 2 * i + 1]]) as i64;
            let mut e = Py::dict();
            e.set("row", row).set("item_row", v(0)).set("count", v(1)).set("gold", v(2)).set("coins", v(3));
            chests.push(e);
        }
    }
    for (key, list) in [("maps", maps), ("chests", chests)] {
        if !list.is_empty() || doc.get(key).is_some() {
            doc.set(key, Py::List(list));
        }
    }
    if dumps_utf8_with_indent(&doc, 1) == before { Ok(()) } else { save_registry(root, &doc) }
}

pub(crate) fn space_count(name: &str) -> u32 {
    space(name).0
}

fn has_row_entry(doc: &Py, key: &str, row: usize) -> bool {
    doc.get(key)
        .and_then(Py::as_list)
        .is_some_and(|l| l.iter().any(|e| e.get("row").and_then(Py::as_int) == Some(row as i64)))
}

/// `_editor_patch`: set `space` to `count` in mod/code/code.bin (made on the active version), Luma-checked.
/// When `count` returns to the retail count, restores exact retail `SubSub` instruction encodings so `code.bin`
/// becomes bit-identical to the base executable (allowing `ModCode::save` to remove `mod/code/code.bin`).
fn editor_patch(root: &Path, space_name: &str, count: u32, extra: Option<Extra>) -> Result<Py, String> {
    let mc = ModCode::new(root);
    mc.check_base(root)?;
    let (retail, sites) = space(space_name);
    let (mut code, mut log) = patch_count(&mc.current(root)?, space_name, count)?;
    if count == retail
        && let Ok(base) = std::fs::read(codebin::version_code_path(root))
        && base.len() == code.len()
    {
        for &(addr, kind, _) in sites {
            if kind == SubSub {
                let o = (addr - BASE) as usize;
                code[o - 4..o + 4].copy_from_slice(&base[o - 4..o + 4]);
            }
        }
    }
    if let Some(f) = extra {
        let (c, line) = f(&code)?;
        code = c;
        log.push(line);
    }
    let problems = codebin::luma_check(root, &code)?;
    if !problems.is_empty() {
        return Err(format!("the patched code.bin would crash a real 3DS: {}", problems.join("; ")));
    }
    let mut edits = mc.edits();
    let mut ids = match edits.get("new_ids") {
        Some(d @ Py::Dict(_)) => d.clone(),
        _ => Py::dict(),
    };
    if count == retail {
        if let Py::Dict(items) = &mut ids {
            items.retain(|(k, _)| k != space_name);
        }
    } else {
        ids.set(space_name, count);
    }
    let ids_empty = matches!(&ids, Py::Dict(items) if items.is_empty());
    if ids_empty {
        if let Py::Dict(items) = &mut edits {
            items.retain(|(k, _)| k != "new_ids");
        }
    } else {
        edits.set("new_ids", ids);
    }
    mc.save(root, &code, edits)?;
    Ok(strs(&log))
}

/// `free_level_name`: `<area>_9NN<variant>`, a room number the game does not have.
pub fn free_level_name(root: &Path, donor: &str) -> Result<String, String> {
    let romfs = root.join("game_data").join("romfs").join("level3d");
    let taken = new_levels(root);
    free_name(donor, |name| taken.iter().any(|t| t == name) || romfs.join(format!("{name}.pack")).exists())
}

/// A name for a level in the area of `like`.
pub(crate) fn free_name(like: &str, taken: impl Fn(&str) -> bool) -> Result<String, String> {
    let chars: Vec<char> = like.chars().collect();
    let head: String = chars.iter().take(5).collect();
    let last = chars.last().copied().unwrap_or('a');
    let free = (0..100).map(|n| format!("{head}9{n:02}{last}")).find(|name| !taken(name));
    free.ok_or_else(|| format!("no free level name left in area {}", chars.iter().take(4).collect::<String>()))
}

/// Names of the levels this project added.
pub(crate) fn new_levels(root: &Path) -> Vec<String> {
    registry(root).get("maps").and_then(Py::as_list).unwrap_or(&[]).iter().filter_map(|m| m.get("name").and_then(Py::as_str).map(str::to_string)).collect()
}

/// `_derive_level_files`: the donor's extracted files under the new level's name. `own`: the level's files (path in the
/// RomFS, content) when it does not look like its donor any more; only these are made.
fn derive_level_files(root: &Path, donor: &str, name: &str, own: Option<&[(String, Vec<u8>)]>) -> Result<Vec<String>, String> {
    let io = |e: std::io::Error| e.to_string();
    let mut made = vec![];
    let gd = root.join("game_data");
    for (rel, rename) in [
        (format!("level3d/{donor}.pack"), false),
        (format!("level2d/{donor}.pack"), false),
        (format!("3d/bg/{donor}.pack"), true),
        (format!("ui/map/{donor}_3d.pack"), true),
        (format!("ui/map/{donor}_2d.pack"), true),
    ] {
        let src = gd.join("romfs").join(&rel);
        let t = gd.join("romfs").join(rel.replace(donor, name));
        let given = own.map(|list| list.iter().find(|(f, _)| *f == rel.replace(donor, name)).map(|(_, d)| d));
        let data = match given {
            Some(None) => continue,
            Some(Some(d)) => d.clone(),
            None if !src.is_file() => continue,
            None if rename => pack::rename_members(&std::fs::read(&src).map_err(io)?, donor, name)?,
            None => std::fs::read(&src).map_err(io)?,
        };
        std::fs::create_dir_all(t.parent().unwrap_or(root)).map_err(io)?;
        std::fs::write(&t, &data).map_err(io)?;
        made.push(win(t.strip_prefix(root).unwrap_or(&t)));
        let stem = &rel[..rel.len() - 5];
        let d = gd.join("packs").join(stem);
        if d.is_dir() || given.is_some() {
            let nd = gd.join("packs").join(stem.replace(donor, name));
            std::fs::create_dir_all(&nd).map_err(io)?;
            for f in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                if !f.path().is_file() {
                    continue;
                }
                let fname = f.file_name().to_string_lossy().into_owned();
                let tf = nd.join(fname.replace(donor, name));
                if fname == "_pack.json" {
                    let text = std::fs::read_to_string(f.path()).map_err(io)?;
                    crate::extract::write_text(&tf, &text.replace("\r\n", "\n").replace(donor, name)).map_err(io)?;
                } else {
                    std::fs::copy(f.path(), &tf).map_err(io)?;
                }
            }
            if let Some(Some(data)) = given {
                let p = pack::Pack::parse(data)?;
                for e in p.entries.iter().filter(|e| !e.name.contains(['/', '\\', ':'])) {
                    std::fs::write(nd.join(&e.name), p.data(e)).map_err(io)?;
                }
            }
            made.push(win(nd.strip_prefix(root).unwrap_or(&nd)));
        }
    }
    let (src_dir, dst_dir) = (root.join("game_assets").join("maps").join(donor), root.join("game_assets").join("maps").join(name));
    if src_dir.is_dir() {
        std::fs::create_dir_all(&dst_dir).map_err(io)?;
        for f in std::fs::read_dir(&src_dir).map_err(io)?.flatten() {
            let fname = f.file_name().to_string_lossy().into_owned();
            if !f.path().is_file() || fname.contains(".patched.") {
                continue;
            }
            if fname == "scene.json" || fname == "scene2d.json" {
                let mut doc = load_file(&f.path())?;
                if let Py::Dict(items) = &mut doc {
                    for (k, v) in items.iter_mut() {
                        if let Py::Str(s) = v
                            && (k == "id" || ["level3d", "level2d", "3d\\bg", "3d/bg"].iter().any(|t| s.contains(t))) {
                                *s = s.replace(donor, name);
                            }
                    }
                }
                let mut nl = Py::dict();
                nl.set("donor", donor);
                doc.set("new_level", nl);
                crate::extract::write_text(&dst_dir.join(&fname), &dumps_utf8_with_indent(&doc, 1)).map_err(io)?;
            } else {
                std::fs::copy(f.path(), dst_dir.join(&fname)).map_err(io)?;
            }
        }
        made.push(win(dst_dir.strip_prefix(root).unwrap_or(&dst_dir)));
    }
    Ok(made)
}

/// The files of a level from another mod, for the editor: what it is made from here is that level itself. The entry of
/// the editor's list; [`register`] puts it there.
pub(crate) fn derive_level(root: &Path, name: &str, row: usize, title: &str, donor: &str, files: &[(String, Vec<u8>)]) -> Result<Py, String> {
    let io = |e: std::io::Error| e.to_string();
    let made = derive_level_files(root, donor, name, Some(files))?;
    let dir = root.join("game_assets/maps").join(name);
    let packs = root.join("game_data/packs");
    if dir.join("scene.json").is_file() {
        let data = std::fs::read(packs.join("level3d").join(name).join("level3d.bxon")).map_err(io)?;
        let structure = crate::bxon::StructDecoder::new(&data)?.decode()?;
        let mut doc = load_file(&dir.join("scene.json"))?;
        doc.set("objects", Py::List(crate::maps::candidates(root, &structure, &data)?)).set("size", data.len());
        crate::extract::write_text(&dir.join("scene.json"), &dumps_utf8_with_indent(&doc, 1)).map_err(io)?;
        if dir.join("structure.json").is_file() {
            crate::extract::write_text(&dir.join("structure.json"), &crate::json::dumps_indent2(&structure)).map_err(io)?;
        }
        std::fs::write(dir.join("level3d.source.bxon"), &data).map_err(io)?;
    }
    for m in ["level2d.bxon", "leveldmap.bxon"] {
        let from = packs.join("level2d").join(name).join(m);
        if from.is_file() && dir.join(m).is_file() {
            std::fs::copy(from, dir.join(m)).map_err(io)?;
        }
    }
    if dir.join("scene2d.json").is_file() {
        crate::map2d_export::refresh_level(root, name)?;
    }
    let mut e = Py::dict();
    e.set("id", row)
        .set("name", name)
        .set("title", title)
        .set("donor", donor)
        .set("derived", Py::List(made.into_iter().map(Py::Str).collect()))
        .set("files", Py::List(files.iter().map(|(f, _)| Py::Str(win(Path::new(&format!("romfs/{f}"))))).collect()));
    Ok(e)
}

/// The files that the editor made for a level of this project.
pub(crate) fn derived_of(entry: &Py) -> Vec<String> {
    entry.get("derived").and_then(Py::as_list).unwrap_or(&[]).iter().filter_map(Py::as_str).map(|p| p.replace('\\', "/")).collect()
}

pub fn editor_add_map(root: &Path, donor: &str, title: &str) -> Result<Py, String> {
    let name = free_level_name(root, donor)?;
    let mut rep = Ctx::new(root, &root.join("mod"), None).add_map(donor, &name, None)?;
    let map_id = rep.get("map_id").and_then(Py::as_int).unwrap_or(0);
    rep.set("code_sites", editor_patch(root, "map", map_id as u32 + 1, None)?);
    let derived = Py::List(derive_level_files(root, donor, &name, None)?.into_iter().map(Py::Str).collect());
    rep.set("derived", derived.clone());
    let mut doc = registry(root);
    let mut e = Py::dict();
    e.set("id", map_id)
        .set("name", name.as_str())
        .set("title", if title.is_empty() { name.as_str() } else { title })
        .set("donor", donor)
        .set("derived", derived)
        .set("files", rep.get("files").cloned().unwrap_or(Py::List(vec![])));
    push(&mut doc, "maps", e);
    save_registry(root, &doc)?;
    Ok(rep)
}

pub fn editor_add_item(root: &Path, donor_row: usize, name: &str) -> Result<Py, String> {
    let mut rep = Ctx::new(root, &root.join("mod"), None).add_item(donor_row, name, None)?;
    let row = rep.get("item_row").and_then(Py::as_int).unwrap_or(0) as u32;
    rep.set("code_sites", editor_patch(root, "item", row + 1, item_extra(row + 1))?);
    let mut doc = registry(root);
    let mut e = Py::dict();
    e.set("row", row).set("id", rep.get("id").cloned().unwrap_or(Py::Null)).set("name", name).set("donor_row", donor_row);
    push(&mut doc, "items", e);
    save_registry(root, &doc)?;
    Ok(rep)
}

pub fn editor_add_monster(root: &Path, donor_row: usize, name: &str) -> Result<Py, String> {
    let mut rep = Ctx::new(root, &root.join("mod"), None).add_monster(donor_row, name, None)?;
    let row = rep.get("monster_row").and_then(Py::as_int).unwrap_or(0) as u32;
    rep.set("code_sites", editor_patch(root, "monster", row + 1, Some(install_kill_guard))?);
    let mut doc = registry(root);
    let mut e = Py::dict();
    e.set("row", row).set("name", name).set("donor_row", donor_row);
    push(&mut doc, "monsters", e);
    save_registry(root, &doc)?;
    Ok(rep)
}

/// Delete a custom monster from the editor's mod.
///
/// * If `row < RETAIL_MONSTER_COUNT` and `row` is a retail placeholder slot, restores that slot in all
///   five monster tables back to its exact retail placeholder state.
/// * If `row == count - 1` (the last appended custom monster), shrinks all five monster tables (also
///   trimming any immediately preceding cleared custom slots) and lowers the monster count in
///   `mod/code/code.bin` (uninstalling `KILL_GUARD` when returning to 1,043).
/// * If `RETAIL_MONSTER_COUNT <= row < count - 1` (a middle custom monster), clears `row` into an empty
///   reusable placeholder slot without shifting higher custom monster IDs.
pub fn editor_delete_monster(root: &Path, row: usize) -> Result<Py, String> {
    let ctx = Ctx::new(root, &root.join("mod"), None);
    let retail_base = ctx.retail_member("gamecmn.pack", "enemy_base.bxon")?;
    let mod_base = ctx.member("gamecmn.pack", "enemy_base.bxon")?;
    let count = geometry(&mod_base)?.0;
    if row >= count {
        return Err(format!("monster row #{row} is out of range (table has {count} rows)"));
    }

    if row < RETAIL_MONSTER_COUNT {
        if !is_enemy_base_placeholder(&retail_base, row) {
            return Err(format!("monster #{row} is a retail game monster and cannot be deleted (use Revert monster instead)"));
        }
        let mut restored = Vec::with_capacity(MONSTER_TABLES.len());
        let mut log = Vec::new();
        for &(pack_rel, m) in MONSTER_TABLES {
            let cur = ctx.member(pack_rel, m)?;
            let ret = ctx.retail_member(pack_rel, m)?;
            let fixed = restore_retail_row(&cur, &ret, row)?;
            log.push(format!("{pack_rel}:{m} row #{row} restored to retail placeholder"));
            restored.push((format!("{pack_rel}:{m}"), fixed));
        }
        ctx.stage_all(&restored)?;
        let mut doc = registry(root);
        remove_row_entry(&mut doc, "monsters", row);
        save_registry(root, &doc)?;
        let mut rep = Py::dict();
        rep.set("mode", "restored_placeholder")
            .set("row", row)
            .set("monster_rows", count)
            .set("tables", strs(&log));
        return Ok(rep);
    }

    // Verify all 5 monster tables agree on the current row count before mutating anything.
    let mut loaded = Vec::with_capacity(MONSTER_TABLES.len());
    for &(pack_rel, m) in MONSTER_TABLES {
        let data = ctx.member(pack_rel, m)?;
        let n = geometry(&data)?.0;
        if n != count {
            return Err(format!("{pack_rel}:{m} has {n} rows, expected {count}"));
        }
        loaded.push((format!("{pack_rel}:{m}"), data));
    }

    let mut doc = registry(root);
    remove_row_entry(&mut doc, "monsters", row);

    if row == count - 1 {
        // Validate code.bin before touching any table pack so we never leave mismatched counts.
        ModCode::new(root).check_base(root)?;
        let mut new_count = count - 1;
        while new_count > RETAIL_MONSTER_COUNT
            && !has_row_entry(&doc, "monsters", new_count - 1)
            && is_enemy_base_placeholder(&mod_base, new_count - 1)
        {
            new_count -= 1;
        }
        let trimmed_extra = (count - 1) - new_count;
        let mut shrunk = Vec::with_capacity(loaded.len());
        let mut log = Vec::new();
        for (key, data) in loaded {
            let s = truncate_rows(&data, new_count)?;
            log.push(format!("{key} {} -> {} B ({count} -> {new_count} rows)", data.len(), s.len()));
            shrunk.push((key, s));
        }
        ctx.stage_all_allow_shrink(&shrunk)?;
        let extra = (new_count == RETAIL_MONSTER_COUNT).then_some(uninstall_kill_guard as Extra);
        let code_sites = editor_patch(root, "monster", new_count as u32, extra)?;
        save_registry(root, &doc)?;
        let mut rep = Py::dict();
        rep.set("mode", "truncated")
            .set("row", row)
            .set("monster_rows", new_count)
            .set("trimmed_extra", trimmed_extra)
            .set("tables", strs(&log))
            .set("code_sites", code_sites);
        Ok(rep)
    } else {
        // Middle custom row: clear into an empty reusable placeholder slot so higher custom IDs never shift.
        let cleared = clear_custom_base_row(&mod_base, &retail_base, row)?;
        ctx.stage("gamecmn.pack", "enemy_base.bxon", &cleared)?;
        save_registry(root, &doc)?;
        let mut rep = Py::dict();
        rep.set("mode", "cleared")
            .set("row", row)
            .set("monster_rows", count);
        Ok(rep)
    }
}

pub fn editor_add_chest(root: &Path, item_row: u32, count: u32, gold: u32, coins: u32) -> Result<Py, String> {
    let mut rep = Ctx::new(root, &root.join("mod"), None).add_chest(item_row, count, None, gold, coins)?;
    let row = rep.get("chest_row").and_then(Py::as_int).unwrap_or(0) as u32;
    rep.set("code_sites", editor_patch(root, "chest", row + 1, chest_extra(row + 1))?);
    let mut doc = registry(root);
    let mut e = Py::dict();
    e.set("row", row).set("item_row", item_row).set("count", count).set("gold", gold).set("coins", coins);
    push(&mut doc, "chests", e);
    save_registry(root, &doc)?;
    Ok(rep)
}

/// `editor_status`: current row counts and how many items are left.
pub fn editor_status(root: &Path) -> Result<Py, String> {
    let c = Ctx::new(root, &root.join("mod"), None);
    let item_rows = geometry(&c.member(ITEM_TABLES[0].0, ITEM_TABLES[0].1)?)?.0;
    let mut out = Py::dict();
    out.set("map_rows", geometry(&c.member(MAP_TABLES[0].0, MAP_TABLES[0].1)?)?.0)
        .set("item_rows", item_rows)
        .set("items_left", (crate::save_ext::CAPACITY as i64 - item_rows as i64).max(0))
        .set("monster_rows", geometry(&c.member(MONSTER_TABLES[0].0, MONSTER_TABLES[0].1)?)?.0)
        .set("chest_rows", geometry(&c.member(CHEST_TABLES[0].0, CHEST_TABLES[0].1)?)?.0);
    for (k, v) in registry(root).items() {
        out.set(k, v.clone());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    //! Rust twin of the count-site cases in tests/test_save_ext.py.
    use super::*;

    fn retail() -> Option<Vec<u8>> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../original/exefs/code.decompressed.bin")).ok()
    }

    #[test]
    fn item_count_patch_caps_the_mask_loops() {
        let Some(code) = retail() else { return };
        let code = patch_count(&code, "item", 3000).unwrap().0;
        for (addr, _) in CAPPED_SITES {
            assert_eq!(site_count(&code, *addr, Lit).unwrap(), ITEM_SAVE_LIMIT);
        }
        assert_eq!(site_count(&code, 0x14F78C, Lit).unwrap(), 3000);
    }

    #[test]
    fn chest_count_patch_raises_every_bound() {
        let Some(code) = retail() else { return };
        let counts = |c: &[u8]| CHEST_COUNT_SITES.iter().map(|(a, k, _)| site_count(c, *a, *k).unwrap()).collect::<Vec<_>>();
        assert_eq!(counts(&code), vec![774; 4]);
        assert_eq!(counts(&patch_count(&code, "chest", 1984).unwrap().0), vec![1984; 4]);
    }

    #[test]
    fn monster_add_and_delete_roundtrips_tables_and_code() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let retail_code_path = repo.join("original/exefs/code.decompressed.bin");
        let retail_exh_path = repo.join("original/exheader.bin");
        if !retail_code_path.is_file() || !retail_exh_path.is_file() {
            return;
        }
        let root = std::env::temp_dir().join("dqxi_delete_monster_test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("original/exefs")).unwrap();
        std::fs::create_dir_all(root.join("game_data/romfs")).unwrap();
        std::fs::copy(&retail_code_path, root.join("original/exefs/code.decompressed.bin")).unwrap();
        std::fs::copy(&retail_exh_path, root.join("original/exheader.bin")).unwrap();
        for pack_rel in ["gamecmn.pack", "fieldcmn.pack", "battlecmn.pack"] {
            let src = repo.join("game_data/romfs").join(pack_rel);
            if !src.is_file() {
                let _ = std::fs::remove_dir_all(&root);
                return;
            }
            std::fs::copy(&src, root.join("game_data/romfs").join(pack_rel)).unwrap();
        }

        // 1. Add two custom monsters (#1043 and #1044)
        let r1 = editor_add_monster(&root, 3, "Test Slime A").unwrap();
        assert_eq!(r1.get("monster_row").and_then(Py::as_int), Some(1043));
        let r2 = editor_add_monster(&root, 14, "Test Slime B").unwrap();
        assert_eq!(r2.get("monster_row").and_then(Py::as_int), Some(1044));
        assert!(root.join("mod/code/code.bin").is_file());

        // 2. Delete middle custom monster #1043 -> cleared into placeholder, count stays 1045 so #1044 doesn't shift
        let d1 = editor_delete_monster(&root, 1043).unwrap();
        assert_eq!(d1.get("mode").and_then(Py::as_str), Some("cleared"));
        assert_eq!(d1.get("monster_rows").and_then(Py::as_int), Some(1045));
        let base_mid = Ctx::new(&root, &root.join("mod"), None).member("gamecmn.pack", "enemy_base.bxon").unwrap();
        assert!(is_enemy_base_placeholder(&base_mid, 1043));
        assert!(!is_enemy_base_placeholder(&base_mid, 1044));

        // 3. Delete last custom monster #1044 -> truncates #1044 AND trailing cleared #1043 back to 1043, removes code.bin!
        let d2 = editor_delete_monster(&root, 1044).unwrap();
        assert_eq!(d2.get("mode").and_then(Py::as_str), Some("truncated"));
        assert_eq!(d2.get("monster_rows").and_then(Py::as_int), Some(1043));
        assert_eq!(d2.get("trimmed_extra").and_then(Py::as_int), Some(1));
        assert!(!root.join("mod/code/code.bin").exists(), "mod/code/code.bin should be removed when restored to retail");
        assert!(registry(&root).get("monsters").and_then(Py::as_list).unwrap().is_empty());

        // 4. Retail non-placeholder monster cannot be deleted
        assert!(editor_delete_monster(&root, 3).is_err());

        // 5. Retail placeholder monster (e.g. #925) can be restored after customization
        let ph = retail_monster_placeholders(&root)[0];
        let ctx = Ctx::new(&root, &root.join("mod"), None);
        let base_cur = ctx.member("gamecmn.pack", "enemy_base.bxon").unwrap();
        let (mut custom_ph, at) = add_string(&base_cur, "Custom PH", true);
        let (_, sz, rt, _) = geometry(&custom_ph).unwrap();
        set_pointer(&mut custom_ph, rt + ph * sz, at);
        ctx.stage("gamecmn.pack", "enemy_base.bxon", &custom_ph).unwrap();
        assert!(!is_enemy_base_placeholder(&ctx.member("gamecmn.pack", "enemy_base.bxon").unwrap(), ph));
        let d3 = editor_delete_monster(&root, ph).unwrap();
        assert_eq!(d3.get("mode").and_then(Py::as_str), Some("restored_placeholder"));
        assert!(is_enemy_base_placeholder(&ctx.member("gamecmn.pack", "enemy_base.bxon").unwrap(), ph));

        let _ = std::fs::remove_dir_all(&root);
    }
}
