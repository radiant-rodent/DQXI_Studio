#!/usr/bin/env python3
"""Add NEW map ids (levels), item rows and monster rows instead of taking over existing ones.

Why taking over slots was needed so far
---------------------------------------
The game loads every BXON table as a whole file, so a bigger table fits in memory. What stops a grown
table is ``code.bin``: it hard-codes the retail row count of each id space in two kinds of places:

* *attach checks*: a table whose header count is not the retail count is silently dropped at boot;
* *bound checks*: ``id < count`` before a row is read.

Raising those constants to the new count, and growing **every** table of the id space by the same rows,
makes the game accept the new ids (docs/reference/NEW_IDS.md has the site lists and the emulator proofs).

Id spaces
---------
* **map** (1,454): 11 tables, 27 sites. A new level also needs packs under a new name: new RomFS paths
  (Azahar's LayeredFS adds them; Luma's needs a rebuilt RomFS, ``export_mod --target 3ds``).
* **item** (2,875): ``item``, ``battle_item``, ``item_kana_order``; 37 sites. The save keeps a 2,880-bit
  "owned" mask (party ``+0x4B30``), so at most **5** new items fit without moving save data.
* **monster** (1,043): ``enemy_base``, ``enemy_battle``, ``enemy_field``, ``enemy_action_array``,
  ``enemy_battleAction``; 6 of 22 sites. The monster book (``enemy_book``) and the per-monster kill counters
  in the save (``u32[1043]`` at party ``+0x3AE4``) stay at 1,043: new monsters have no book entry. The
  kill-counter increment (0x612A94) has no bound check and the array ends where the item mask begins, so
  a guard stub in free code (``KILL_GUARD``) skips counting ids >= 1,043.

    python -m tools.table_extend add-map b002_105a x001_001a <mod dir> [--code code.bin]
    python -m tools.table_extend add-item 0 "Proof herb" <mod dir> [--code code.bin]
    python -m tools.table_extend add-monster 467 "Proofling" <mod dir> [--code code.bin]
    python -m tools.table_extend sites
"""
from __future__ import annotations

import argparse
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

BASE = 0x100000           # code.bin load address
MARK = b"&&&&"
M32 = 0xFFFFFFFF

# --------------------------------------------------------------------------- id spaces
MAP_TABLES = [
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
]
ITEM_TABLES = [("syscmn.pack", "item.bxon"), ("battlecmn.pack", "battle_item.bxon")]
ITEM_ORDER = ("syscmn.pack", "item_kana_order.bxon")      # u16 list of row indices (sort order), one per item
MONSTER_TABLES = [
    ("gamecmn.pack", "enemy_base.bxon"),
    ("gamecmn.pack", "enemy_battle.bxon"),
    ("fieldcmn.pack", "enemy_field.bxon"),
    ("battlecmn.pack", "enemy_action_array.bxon"),
    ("battlecmn.pack", "enemy_battleAction.bxon"),
]
MONSTER_BOOK_TABLES = [("ui/record_3d.pack", "enemy_book.bxon")]      # kept at 1,043 rows (save-backed book)

# Code sites (identical in the retail and English-patch executables).
# "lit": address of ``ldr rX, [pc, #imm]`` whose pool word is the count (pool word rewritten; a pool word
# shared by two sites is fine). "subsub": address of ``subs r1, r1, #b`` after ``sub r1, r0, #a`` (a+b = count).
MAP_COUNT_SITES = [
    (0x12094C, "subsub", "Pack_LoadMasterTables: level_map attach"),
    (0x17DBC4, "subsub", "Ui_WorldMap_Setup: ui_map table attach"),
    (0x17DCDC, "subsub", "Ui_WorldMap_Setup: ui_map table attach"),
    (0x240618, "subsub", "Ui_MapWindow_Init: ui_map table attach"),
    (0x242A6C, "subsub", "Ui_MonsterBookWindow_Ctor: ui_map table attach"),
    (0x242B1C, "subsub", "Ui_MonsterBookWindow_Ctor: ui_map table attach"),
    (0x6DB3B8, "subsub", "level_BGM_group_ref attach"),
    (0x6DF0C0, "lit", "field_level_param attach"),
    (0x157BC8, "lit", "map id bound (name handle)"),
    (0x15EEE4, "lit", "RequestChangeFieldBGMEx map id bound"),
    (0x16598C, "lit", "GetAreaID map id bound"),
    (0x17DAEC, "lit", "Ui_WorldMap_Setup map id bound"),
    (0x192BE8, "lit", "map id bound (visited-map list)"),
    (0x241814, "lit", "map icon map id bound"),
    (0x24209C, "lit", "map icon map id bound"),
    (0x2EB490, "lit", "map id bound (current map)"),
    (0x629A24, "lit", "map id bound (visited-map list)"),
    (0x63CC1C, "lit", "level_map row accessor bound"),
    (0x63CC70, "lit", "level_map row accessor bound"),
    (0x63CE30, "lit", "per-map table (+0x9CC) row accessor bound"),
    (0x63E070, "lit", "field_level_param row accessor bound"),
    (0x63E46C, "lit", "per-map table (+0x9CC) row accessor bound"),
    (0x6F6768, "lit", "script GetAreaID map id bound"),
    (0x6FB918, "lit", "script TrgMapJump map id bound"),
    (0x6FE094, "lit", "script LoadInnMapJump map id bound"),
    (0x702CA8, "lit", "script LoadField map id bound"),
    (0x705ACC, "lit", "script SwapBasicRespawnID map id bound"),
]
NOT_MAP_COUNT = [0x6052B0, 0x59DCD8]          # 0x5AE / 0x5AF loads that are not the map count

ITEM_COUNT_SITES = [
    (0x120498, "lit", "Pack_LoadMasterTables: item + item_kana_order attach"),
    (0x6E183C, "subsub", "battle_item attach"),
    (0x14F78C, "lit", "AddItemInPlayer bound"),
    (0x154A6C, "lit", "ChangeEquipedItem bound"),
    (0x154F98, "lit", "GetItemNumInParty bound"),
    (0x15614C, "lit", "AutoAddItemInParty bound"),
    (0x158144, "lit", "GetCountEquipedItem bound"),
    (0x159D6C, "lit", "ChangeEquipedAddItem bound"),
    (0x15B940, "lit", "AutoRemoveItemInParty bound"),
    (0x18D054, "lit", "text item argument bound"),
    (0x21BE40, "lit", "Ui_TextArg_NextEntry bound"),
    (0x2BB66C, "lit", "Ui_ItemInfoWindow_Ctor 'no item' value (= count)"),
    (0x2C379C, "lit", "item candidate list loop"),
    (0x2C3924, "lit", "item candidate list loop"),
    (0x2C3B18, "lit", "item candidate list loop"),
    (0x2C3CC8, "lit", "item candidate list loop"),
    (0x2C3E5C, "lit", "item candidate list loop"),
    (0x2C43EC, "lit", "item candidate list loop"),
    (0x2C47AC, "lit", "item candidate list loop"),
    (0x2EB430, "lit", "Ui_EquipRow_Update bound"),
    (0x37D748, "lit", "Ui_RecordDetailWindow_UpdateText bound"),
    (0x61BD54, "lit", "Item_LookupRecord bound"),
    (0x629D44, "lit", "Item_CountStorableItems loop (save mask, <= 2880)"),
    (0x629E58, "lit", "Item_CountOwnedTypesFromBitmask loop (save mask, <= 2880)"),
    (0x63CDD8, "lit", "item row accessor bound"),
    (0x63D96C, "lit", "item_kana_order row accessor bound"),
    (0x642F64, "lit", "Item_CountEquipped bound"),
    (0x64CA6C, "lit", "Item_ValidateAndCompactStorage loop (save mask, <= 2880)"),
    (0x66BEB4, "lit", "Item_IsSiblingRecord bound"),
    (0x6F8A78, "lit", "script IsRecipeItem bound"),
    (0x6FA528, "lit", "script GetNeedBoushiTicketNum bound"),
    (0x6FACA8, "lit", "script GetCountEquipedItem bound"),
    (0x6FAEA8, "lit", "script GetItemNumInParty bound"),
    (0x6FF86C, "lit", "script AutoAddItemInParty bound"),
    (0x700830, "lit", "script SetMessageArgItemName bound"),
    (0x7034F0, "lit", "script AddItemInPlayer bound"),
    (0x7036D4, "lit", "script ChangeEquipedItem bound"),
]
ITEM_SAVE_LIMIT = 2880                         # bits of the per-item "owned" mask in the retail save
# Loops that walk the whole "owned" mask and fill fixed 2,880-bit arrays (on the stack or in the save): they stay at
# 2,880 so they never index past those arrays. With the save extension (tools/save_ext.py) new items are simply not
# counted there (item list totals).
CAPPED_SITES = {0x629D44: ITEM_SAVE_LIMIT, 0x629E58: ITEM_SAVE_LIMIT, 0x64CA6C: ITEM_SAVE_LIMIT}

MONSTER_COUNT_SITES = [
    (0x6D9F78, "lit", "enemy_base + enemy_battle attach"),
    (0x6DE750, "subsub", "enemy_field attach"),
    (0x6E0B5C, "lit", "enemy_battleAction + enemy_action_array attach"),
    (0x64F33C, "lit", "Battle_Encounter_BuildConditions: monster id bound"),
    (0x2AB3C8, "lit", "Model_SetupPartsFromTable: monster id bound"),
    (0x2AB474, "lit", "Model_SetupPartsFromTable: part id bound"),
]
# 0x413 sites deliberately left at 1,043: monster book (UI + enemy_book attach 0x242BCC), save kill-counter
# loops (0x629FF4, 0x62A4D4, 0x6323C0, 0x6487FC, 0x64C958), 0x62A1E4, 0x243918, 0x241CAC, 0x3B27D4, and
# 0x5DD318 (a gimmick effect id, not the monster count).
KILL_INCREMENT = 0x612A94                      # count[id]++ (cap 99,999), no bound check
KILL_CALLER = 0x20B0D8                         # bl KILL_INCREMENT after a monster is defeated
KILL_GUARD = 0x724360                          # 5 free words (retail, English patch and the test hook leave them 0);
                                               # past Luma's LayeredFS payload area 0x72403C-0x72423C (tools/luma_check.py)

# Chests and fixed pickups: one fieldcmn/fixed_drop_param row each (u16 item row or 0xFFFF = none, u16 count,
# u16 gold, u16 casino coins), one "opened" bit each in the save. The retail bit array has 800 bits; past that the save extension
# (tools/save_ext.py) holds 1,984.
CHEST_TABLES = [("fieldcmn.pack", "fixed_drop_param.bxon")]
CHEST_COUNT_SITES = [
    (0x6125F0, "lit", "set chest-opened bit bound"),
    (0x66B3B0, "lit", "test chest-opened bit bound"),
    (0x63DCE8, "lit", "fixed_drop_param row accessor bound"),
    (0x6DF44C, "subsub", "fixed_drop_param attach (the table is dropped unless its row count matches)"),
]
CHEST_SAVE_LIMIT = 800

SPACES = {
    "map": {"retail": 1454, "sites": MAP_COUNT_SITES},
    "chest": {"retail": 774, "sites": CHEST_COUNT_SITES},
    "item": {"retail": 2875, "sites": ITEM_COUNT_SITES},
    "monster": {"retail": 1043, "sites": MONSTER_COUNT_SITES},
}


# --------------------------------------------------------------------------- BXON tables
def geometry(data: bytes) -> tuple[int, int, int, int]:
    """(row count, row size, array offset, array end) of the root array."""
    if data[:4] != b"BXON":
        raise ValueError("not a BXON file")
    count, rel = struct.unpack_from("<II", data, 0x20)
    root = 0x24 + rel
    nxt = data.find(MARK, root)
    end = len(data) if nxt < 0 else nxt
    if count == 0 or (end - root) % count:
        raise ValueError("root array is not count x row size")
    return count, (end - root) // count, root, end


def pointer_fields(data: bytes) -> list[int]:
    """Row offsets that hold self-relative pointers: every non-zero value lands behind the array."""
    count, size, root, end = geometry(data)
    out = []
    for off in range(0, size - 3, 4):
        hits, ok = 0, True
        for r in range(count):
            p = root + r * size + off
            v = struct.unpack_from("<I", data, p)[0]
            if not v:
                continue
            if not end <= (p + v) & M32 < len(data):
                ok = False
                break
            hits += 1
        if ok and hits:
            out.append(off)
    return out


def append_rows(data: bytes, source_row: int, rows: int = 1) -> bytes:
    """``data`` with ``rows`` copies of ``source_row`` appended to the root array.

    Everything behind the array moves by ``rows * row size``; pointers inside the moved region keep
    their relative values, pointers in the rows are rewritten. Tables with no blocks behind the
    array (row sizes 1, 2, 6, 10 ...) are just extended."""
    count, size, root, end = geometry(data)
    delta = rows * size
    if end < len(data) and delta % 4:
        raise ValueError("a table with blocks behind its rows needs a 4-byte multiple growth")
    ptrs = pointer_fields(data) if end < len(data) else []
    out = bytearray(data[:end])

    def fix(buf: bytearray, old_pos: int, new_pos: int):
        for off in ptrs:
            v = struct.unpack_from("<I", data, old_pos + off)[0]
            if v:
                t = (old_pos + off + v) & M32
                t += delta if t >= end else 0
                struct.pack_into("<I", buf, new_pos + off, (t - (new_pos + off)) & M32)

    for r in range(count):                              # retail rows: same place, targets moved
        fix(out, root + r * size, root + r * size)
    src = root + source_row * size
    for i in range(rows):
        pos = len(out)
        out += data[src:src + size]
        fix(out, src, pos)
    out += data[end:]
    struct.pack_into("<I", out, 0x20, count + rows)
    _check(data, bytes(out), ptrs, source_row, rows)
    return bytes(out)


def _check(old: bytes, new: bytes, ptrs: list[int], source_row: int, rows: int) -> None:
    """Every retail row and every new row must reach the same bytes as before / as its donor."""
    count, size, root, end = geometry(old)
    n2, s2, r2, e2 = geometry(new)
    assert (n2, s2, r2) == (count + rows, size, root), "geometry"

    def target_bytes(buf, pos, off):
        v = struct.unpack_from("<I", buf, pos + off)[0]
        if not v:
            return None
        t = (pos + off + v) & M32
        n = buf.find(MARK, t)
        return buf[t:(len(buf) if n < 0 else n)]

    for r in list(range(count)) + [count + i for i in range(rows)]:
        o = root + (r if r < count else source_row) * size
        p = r2 + r * size
        for off in range(size):
            if any(q <= off < q + 4 for q in ptrs):
                continue
            assert old[o + off] == new[p + off], f"row {r} byte {off}"
        for q in ptrs:
            assert target_bytes(old, o, q) == target_bytes(new, p, q), f"row {r} pointer +{q}"


def add_string(data: bytes, text: str, encoding: str = "ascii") -> tuple[bytes, int]:
    """Append a ``&&&&``-marked string block; returns (data, offset of the string)."""
    out = bytearray(data)
    while len(out) % 4:
        out += b"@"
    out += MARK
    at = len(out)
    out += text.encode(encoding) + ("\0".encode(encoding))
    return bytes(out), at


def set_pointer(data: bytes, field: int, target: int) -> bytes:
    out = bytearray(data)
    struct.pack_into("<I", out, field, (target - field) & M32)
    return bytes(out)


def row_of_name(level_map: bytes, name: str) -> int:
    count, size, root, _ = geometry(level_map)
    for r in range(count):
        p = root + r * size
        t = p + struct.unpack_from("<I", level_map, p)[0]
        if level_map[t:t + 16].split(b"\0")[0] == name.encode():
            return r
    raise KeyError(name)


# --------------------------------------------------------------------------- code
def _arm_imm(value: int) -> int | None:
    """ARM data-processing immediate field (rot << 8 | imm8) for ``value``, or None."""
    for rot in range(16):
        v = ((value << (2 * rot)) | (value >> (32 - 2 * rot))) & M32 if rot else value
        if v < 256:
            return (rot << 8) | v
    return None


def _imm_value(field: int) -> int:
    rot, v = (field >> 8) & 0xF, field & 0xFF
    return ((v >> (2 * rot)) | (v << (32 - 2 * rot))) & M32 if rot else v


def _split(value: int) -> tuple[int, int]:
    """value = a + b with both ARM immediates (a as large as possible)."""
    for a in sorted({value & ~((1 << s) - 1) for s in range(0, 32, 2)}, reverse=True):
        if _arm_imm(a) is not None and _arm_imm(value - a) is not None:
            return a, value - a
    raise ValueError(f"{value} cannot be split into two ARM immediates")


def site_count(code: bytes, addr: int, kind: str) -> int:
    """The count a site currently holds."""
    o = addr - BASE
    w = struct.unpack_from("<I", code, o)[0]
    if kind == "lit":
        if (w & 0x0F7F0000) != 0x051F0000:
            raise ValueError(f"{addr:#x}: not an ldr [pc] ({w:#010x})")
        imm = w & 0xFFF
        pool = addr + 8 + (imm if w & 0x00800000 else -imm)
        return struct.unpack_from("<I", code, pool - BASE)[0]
    prev = struct.unpack_from("<I", code, o - 4)[0]
    if (prev & 0x0FF00000) != 0x02400000 or (w & 0x0FF00000) != 0x02500000:
        raise ValueError(f"{addr:#x}: not a sub/subs pair ({prev:#010x} {w:#010x})")
    return _imm_value(prev & 0xFFF) + _imm_value(w & 0xFFF)


def patch_count(code: bytes, space: str, new_count: int) -> tuple[bytes, list[str]]:
    """Set every count site of ``space`` to ``new_count`` (sites must hold the retail count or a grown one)."""
    sp = SPACES[space]
    out = bytearray(code)
    log = []
    for addr, kind, what in sp["sites"]:
        want = min(new_count, CAPPED_SITES.get(addr, new_count))
        now = site_count(out, addr, kind)
        if not sp["retail"] <= now < sp["retail"] + 4096:
            raise ValueError(f"{addr:#x}: holds {now}, not a {space} count")
        o = addr - BASE
        if kind == "lit":
            w = struct.unpack_from("<I", out, o)[0]
            imm = w & 0xFFF
            pool = addr + 8 + (imm if w & 0x00800000 else -imm)
            struct.pack_into("<I", out, pool - BASE, want)
            log.append(f"{addr:#x} lit @{pool:#x} {now} -> {want}  ({what})")
        else:
            prev, w = struct.unpack_from("<II", out, o - 4)
            a, b = _split(want)
            struct.pack_into("<II", out, o - 4, (prev & ~0xFFF) | _arm_imm(a), (w & ~0xFFF) | _arm_imm(b))
            log.append(f"{addr:#x} sub #{a:#x} / subs #{b:#x}  ({what})")
    return bytes(out), log


def patch_map_count(code: bytes, new_count: int) -> tuple[bytes, list[str]]:
    return patch_count(code, "map", new_count)


def _branch(at: int, target: int, link: bool) -> int:
    return (0xEB000000 if link else 0xEA000000) | (((target - (at + 8)) >> 2) & 0xFFFFFF)


def install_kill_guard(code: bytes) -> tuple[bytes, str]:
    """Skip the save's kill counter for monster ids >= 1,043 (the array ends where the item mask starts)."""
    out = bytearray(code)
    stub = [0xE59F2008,                                  # ldr r2, [pc, #8]   (= 0x413)
            0xE1510002,                                  # cmp r1, r2
            0x212FFF1E,                                  # bxhs lr
            _branch(KILL_GUARD + 12, KILL_INCREMENT, False),
            SPACES["monster"]["retail"]]
    o = KILL_GUARD - BASE
    cur = out[o:o + 20]
    if cur != b"\0" * 20 and cur != struct.pack("<5I", *stub):
        raise ValueError(f"{KILL_GUARD:#x} is not free in this code.bin")
    struct.pack_into("<5I", out, o, *stub)
    call = struct.unpack_from("<I", out, KILL_CALLER - BASE)[0]
    if call not in (_branch(KILL_CALLER, KILL_INCREMENT, True), _branch(KILL_CALLER, KILL_GUARD, True)):
        raise ValueError(f"{KILL_CALLER:#x} is not the kill-counter call")
    struct.pack_into("<I", out, KILL_CALLER - BASE, _branch(KILL_CALLER, KILL_GUARD, True))
    return bytes(out), f"kill counter guard at {KILL_GUARD:#x}, call {KILL_CALLER:#x} redirected"


# --------------------------------------------------------------------------- helpers
def _member(mod: Path, pack_rel: str, m: str) -> bytes:
    from tools import pack as packlib

    mod_pack = mod / "romfs" / pack_rel
    src = mod_pack if mod_pack.is_file() else ROOT / "game_data" / "romfs" / pack_rel
    p = packlib.Pack.parse(src.read_bytes())
    return bytes(next(e.data for e in p.entries if e.name == m))


def _stage(mod: Path, work: Path, pack_rel: str, m: str, data: bytes) -> None:
    from tools.export_mod import stage_member

    f = work / pack_rel.replace("/", "_") / m
    f.parent.mkdir(parents=True, exist_ok=True)
    f.write_bytes(data)
    stage_member(pack_rel, m, f, mod, work_dir=work / "staged")


def _patch_code(mod: Path, code_in: Path | None, space: str, count: int, extra=None) -> list[str] | None:
    """Patch ``code_in`` into <mod>/code/code.bin (pass <mod>/code/code.bin itself to chain several adds)."""
    if code_in is None:
        return None
    target = mod / "code" / "code.bin"
    code = Path(code_in).read_bytes()
    code, log = patch_count(code, space, count)
    if extra:
        code, line = extra(code)
        log.append(line)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(code)
    return log


def _grow_space(mod: Path, work: Path, tables, donor_row: int) -> tuple[int, dict[str, bytes], list[str]]:
    """Append one copy of ``donor_row`` to every table; all must have the same count. Returns (new row, data, log)."""
    grown, log, count = {}, [], None
    for pack_rel, m in tables:
        data = _member(mod, pack_rel, m)
        n = geometry(data)[0]
        if count is None:
            count = n
        if n != count:
            raise ValueError(f"{pack_rel}:{m} has {n} rows, expected {count}")
        grown[f"{pack_rel}:{m}"] = append_rows(data, donor_row)
        log.append(f"{pack_rel}:{m} {len(data)} -> {len(grown[f'{pack_rel}:{m}'])} B")
    return count, grown, log


def _stage_all(mod: Path, work: Path, grown: dict[str, bytes]) -> None:
    for key, data in grown.items():
        pack_rel, m = key.split(":")
        _stage(mod, work, pack_rel, m, data)


# --------------------------------------------------------------------------- add a map / item / monster
def add_map(donor: str, name: str, mod: Path, code_in: Path | None, work: Path | None = None) -> dict:
    """Give ``name`` a NEW map id (the next one after the retail 1454 ids or the mod's last one)."""
    from tools.new_map import rename_members

    if len(name) != 9:
        raise ValueError("level names are 9 characters (like b002_105a)")
    work = Path(work or ROOT / "build" / "table_extend")
    donor_row = row_of_name(_member(mod, "syscmn.pack", "level_map.bxon"), donor)
    new_id, grown, log = _grow_space(mod, work, MAP_TABLES, donor_row)
    lm = grown["syscmn.pack:level_map.bxon"]
    lm, at = add_string(lm, name)
    _, size, root, _ = geometry(lm)
    grown["syscmn.pack:level_map.bxon"] = set_pointer(lm, root + new_id * size, at)
    _stage_all(mod, work, grown)
    report = {"donor": donor, "donor_row": donor_row, "name": name, "map_id": new_id, "tables": log, "files": []}

    romfs = ROOT / "game_data" / "romfs"
    for rel, rename in ((f"level3d/{donor}.pack", False), (f"level2d/{donor}.pack", False),
                        (f"3d/bg/{donor}.pack", True)):
        if not (romfs / rel).is_file():
            continue
        data = (romfs / rel).read_bytes()
        if rename:
            data = rename_members(data, donor, name)
        t = mod / "romfs" / rel.replace(donor, name)
        t.parent.mkdir(parents=True, exist_ok=True)
        t.write_bytes(data)
        report["files"].append(str(t.relative_to(mod)))
    report["code_sites"] = _patch_code(mod, code_in, "map", new_id + 1)
    return report


def add_item(donor_row: int, name: str, mod: Path, code_in: Path | None, work: Path | None = None) -> dict:
    """A NEW item row (copy of ``donor_row`` with its own name and a fresh ``id``). At most 5 (save mask)."""
    from tools.table_edit import Table

    work = Path(work or ROOT / "build" / "table_extend")
    new_row, grown, log = _grow_space(mod, work, ITEM_TABLES, donor_row)
    from tools.save_ext import CAPACITY

    if new_row + 1 > CAPACITY:
        raise ValueError(f"item {new_row} would not fit the save extension's {CAPACITY}-bit arrays")
    item = grown["syscmn.pack:item.bxon"]
    item, at = add_string(item, name, "utf-16-le")
    _, size, root, _ = geometry(item)
    item = set_pointer(item, root + new_row * size, at)         # +0x00 = name (UTF-16)
    t = Table("syscmn/item.json", item)
    fid = t.field("id")
    fresh = max(t.read(r, fid) for r in range(len(t))) + 1
    t.write(new_row, fid, fresh)
    grown["syscmn.pack:item.bxon"] = bytes(t.raw)
    order = bytearray(_member(mod, *ITEM_ORDER))
    if struct.unpack_from("<I", order, 0x20)[0] != new_row:
        raise ValueError("item_kana_order count does not match the item table")
    order += struct.pack("<H", new_row)
    struct.pack_into("<I", order, 0x20, new_row + 1)
    grown[":".join(ITEM_ORDER)] = bytes(order)
    log.append(f"{':'.join(ITEM_ORDER)} +1 index")
    _stage_all(mod, work, grown)
    return {"donor_row": donor_row, "name": name, "item_row": new_row, "id": fresh, "tables": log,
            "code_sites": _patch_code(mod, code_in, "item", new_row + 1, _item_extra(new_row + 1))}


def _item_extra(count: int):
    """Past 2,880 items the save's per-item bits move to the save extension (tools/save_ext.py)."""
    if count <= ITEM_SAVE_LIMIT:
        return None

    def extra(code: bytes) -> tuple[bytes, str]:
        from tools import save_ext

        code, log = save_ext.install(code)
        return code, log[-1]
    return extra


def add_chest(item_row: int, count: int, mod: Path, code_in: Path | None, work: Path | None = None,
              gold: int = 0, coins: int = 0) -> dict:
    """A NEW fixed_drop_param row: what one chest gives (``item_row`` x ``count``; item_row 0xFFFF = ``gold`` or
    casino ``coins``), with its own "opened" bit in the save. Point a chest record's "drop row" at the returned row."""
    from tools.save_ext import TREASURE_CAPACITY

    work = Path(work or ROOT / "build" / "table_extend")
    new_row, grown, log = _grow_space(mod, work, CHEST_TABLES, 0)
    if new_row + 1 > TREASURE_CAPACITY:
        raise ValueError(f"chest {new_row} would not fit the save extension's {TREASURE_CAPACITY} chest bits")
    key = ":".join(CHEST_TABLES[0])
    d = bytearray(grown[key])
    _, size, root, _ = geometry(d)
    struct.pack_into("<HHHH", d, root + new_row * size, item_row & 0xFFFF, count, gold, coins)
    grown[key] = bytes(d)
    _stage_all(mod, work, grown)
    return {"chest_row": new_row, "item_row": item_row, "count": count, "gold": gold, "coins": coins, "tables": log,
            "code_sites": _patch_code(mod, code_in, "chest", new_row + 1, _chest_extra(new_row + 1))}


def _chest_extra(count: int):
    """Past 800 chests the save's "opened" bits move to the save extension (tools/save_ext.py)."""
    if count <= CHEST_SAVE_LIMIT:
        return None

    def extra(code: bytes) -> tuple[bytes, str]:
        from tools import save_ext

        code, log = save_ext.install(code)
        return code, log[-1]
    return extra


def add_monster(donor_row: int, name: str, mod: Path, code_in: Path | None, work: Path | None = None) -> dict:
    """A NEW monster row (copy of ``donor_row`` with its own name); no monster-book entry."""
    work = Path(work or ROOT / "build" / "table_extend")
    new_row, grown, log = _grow_space(mod, work, MONSTER_TABLES, donor_row)
    base = grown["gamecmn.pack:enemy_base.bxon"]
    base, at = add_string(base, name, "utf-16-le")
    _, size, root, _ = geometry(base)
    grown["gamecmn.pack:enemy_base.bxon"] = set_pointer(base, root + new_row * size, at)    # +0x00 = name
    _stage_all(mod, work, grown)
    return {"donor_row": donor_row, "name": name, "monster_row": new_row, "tables": log,
            "code_sites": _patch_code(mod, code_in, "monster", new_row + 1, install_kill_guard)}


# --------------------------------------------------------------------------- the editor's mod (DQXI Studio)
# DQXI Studio runs these on mod/ and mod/code/code.bin (tools/code_edit.py keeps that file's base version).
# editor_projects/new_ids.json lists what was added, so the editor can name new levels, items and monsters.
REGISTRY = ROOT / "editor_projects" / "new_ids.json"


def registry() -> dict:
    import json

    try:
        doc = json.loads(REGISTRY.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        doc = {}
    for k in ("maps", "items", "monsters", "chests"):
        doc.setdefault(k, [])
    return doc


def _save_registry(doc: dict) -> None:
    import json

    REGISTRY.parent.mkdir(parents=True, exist_ok=True)
    REGISTRY.write_text(json.dumps(doc, indent=1, ensure_ascii=False), encoding="utf-8")


def _editor_patch(space: str, count: int, extra=None) -> list[str]:
    """Raise ``space`` to ``count`` in mod/code/code.bin (made on the active version) and check it for Luma."""
    from tools import code_edit, luma_check

    code_edit.check_base()
    code, log = patch_count(code_edit.current_code(), space, count)
    if extra:
        code, line = extra(code)
        log.append(line)
    problems = luma_check.check(code)
    if problems:
        raise ValueError("the patched code.bin would crash a real 3DS: " + "; ".join(problems))
    edits = code_edit._edits()
    edits.setdefault("new_ids", {})[space] = count
    code_edit._save(code, edits)
    return log


def _editor_mod() -> Path:
    return ROOT / "mod"


def free_level_name(donor: str) -> str:
    """``<area>_9NN<variant>`` (e.g. b002_901a): the donor's area, a room number the game does not have."""
    romfs = ROOT / "game_data" / "romfs" / "level3d"
    taken = {m["name"] for m in registry()["maps"]}
    for n in range(100):
        name = f"{donor[:5]}9{n:02d}{donor[-1]}"
        if name not in taken and not (romfs / f"{name}.pack").exists():
            return name
    raise ValueError(f"no free level name left in area {donor[:4]}")


def _derive_level_files(donor: str, name: str) -> list[str]:
    """Give the new level the donor's extracted files under its own name, so every editor tool and the Level
    Editor treat it like any other level (game_data stays retail for every existing name)."""
    import json
    import shutil

    from tools.new_map import rename_members

    made = []
    gd = ROOT / "game_data"
    for rel, rename in ((f"level3d/{donor}.pack", False), (f"level2d/{donor}.pack", False), (f"3d/bg/{donor}.pack", True)):
        src = gd / "romfs" / rel
        if not src.is_file():
            continue
        data = src.read_bytes()
        if rename:
            data = rename_members(data, donor, name)
        t = gd / "romfs" / rel.replace(donor, name)
        t.write_bytes(data)
        made.append(str(t.relative_to(ROOT)))
        d = gd / "packs" / rel[:-5]
        if d.is_dir():
            nd = gd / "packs" / rel[:-5].replace(donor, name)
            nd.mkdir(parents=True, exist_ok=True)
            for f in d.iterdir():
                if f.is_file():
                    tf = nd / f.name.replace(donor, name)
                    if f.name == "_pack.json":
                        tf.write_text(f.read_text(encoding="utf-8").replace(donor, name), encoding="utf-8")
                    else:
                        shutil.copyfile(f, tf)
            made.append(str(nd.relative_to(ROOT)))
    src_dir, dst_dir = ROOT / "game_assets" / "maps" / donor, ROOT / "game_assets" / "maps" / name
    if src_dir.is_dir():
        dst_dir.mkdir(parents=True, exist_ok=True)
        for f in src_dir.iterdir():
            if not f.is_file() or ".patched." in f.name:
                continue                                    # the donor's own edits stay with the donor
            if f.name in ("scene.json", "scene2d.json"):
                doc = json.loads(f.read_text(encoding="utf-8"))
                for k, v in list(doc.items()):
                    if k == "id" or (isinstance(v, str) and any(t in v for t in ("level3d", "level2d", "3d\\bg", "3d/bg"))):
                        doc[k] = v.replace(donor, name)
                doc["new_level"] = {"donor": donor}
                (dst_dir / f.name).write_text(json.dumps(doc, indent=1, ensure_ascii=False), encoding="utf-8")
            else:
                shutil.copyfile(f, dst_dir / f.name)
        made.append(str(dst_dir.relative_to(ROOT)))
    return made


def editor_add_map(donor: str, title: str) -> dict:
    name = free_level_name(donor)
    rep = add_map(donor, name, _editor_mod(), None)
    rep["code_sites"] = _editor_patch("map", rep["map_id"] + 1)
    rep["derived"] = _derive_level_files(donor, name)
    doc = registry()
    doc["maps"].append({"id": rep["map_id"], "name": name, "title": title or name, "donor": donor,
                        "derived": rep["derived"], "files": rep["files"]})
    _save_registry(doc)
    return rep


def editor_add_item(donor_row: int, name: str) -> dict:
    rep = add_item(donor_row, name, _editor_mod(), None)
    rep["code_sites"] = _editor_patch("item", rep["item_row"] + 1, _item_extra(rep["item_row"] + 1))
    doc = registry()
    doc["items"].append({"row": rep["item_row"], "id": rep["id"], "name": name, "donor_row": donor_row})
    _save_registry(doc)
    return rep


def editor_add_monster(donor_row: int, name: str) -> dict:
    rep = add_monster(donor_row, name, _editor_mod(), None)
    rep["code_sites"] = _editor_patch("monster", rep["monster_row"] + 1, install_kill_guard)
    doc = registry()
    doc["monsters"].append({"row": rep["monster_row"], "name": name, "donor_row": donor_row})
    _save_registry(doc)
    return rep


def editor_add_chest(item_row: int, count: int = 1, gold: int = 0, coins: int = 0) -> dict:
    rep = add_chest(item_row, count, _editor_mod(), None, gold=gold, coins=coins)
    rep["code_sites"] = _editor_patch("chest", rep["chest_row"] + 1, _chest_extra(rep["chest_row"] + 1))
    doc = registry()
    doc.setdefault("chests", []).append({"row": rep["chest_row"], "item_row": item_row, "count": count, "gold": gold,
                                         "coins": coins})
    _save_registry(doc)
    return rep


def _item_capacity() -> int:
    from tools.save_ext import CAPACITY

    return CAPACITY


def editor_status() -> dict:
    """What the editor shows before adding: current row counts and how many items are left."""
    mod = _editor_mod()
    item_rows = geometry(_member(mod, *ITEM_TABLES[0]))[0]
    return {"map_rows": geometry(_member(mod, *MAP_TABLES[0]))[0],
            "item_rows": item_rows, "items_left": max(0, _item_capacity() - item_rows),
            "monster_rows": geometry(_member(mod, *MONSTER_TABLES[0]))[0],
            "chest_rows": geometry(_member(mod, *CHEST_TABLES[0]))[0], **registry()}


def main(argv: list[str] | None = None) -> int:
    import json

    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    a = sub.add_parser("add-map", help="clone a level under a new name and a NEW map id")
    a.add_argument("donor")
    a.add_argument("name")
    a.add_argument("mod", type=Path)
    a.add_argument("--code", type=Path, help="code.bin to patch into <mod>/code/code.bin")
    for kind in ("item", "monster"):
        s = sub.add_parser(f"add-{kind}", help=f"a NEW {kind} row copied from a donor row")
        s.add_argument("donor_row", type=int)
        s.add_argument("name")
        s.add_argument("mod", type=Path)
        s.add_argument("--code", type=Path)
    sub.add_parser("sites", help="print the code sites of every id space")
    e = sub.add_parser("editor", help="DQXI Studio: add to mod/ and mod/code/code.bin, list in editor_projects/new_ids.json")
    e.add_argument("what", choices=["map", "item", "monster", "chest", "status"])
    e.add_argument("donor", nargs="?", help="donor level name (map), donor row (item, monster), item row (chest; 65535 = gold)")
    e.add_argument("name", nargs="?", default="", help="item / monster name, the level's title, or the chest's count")
    e.add_argument("--gold", type=int, default=0, help="chest: gold amount when the item row is 65535")
    e.add_argument("--coins", type=int, default=0, help="chest: casino coins when the item row is 65535")
    args = ap.parse_args(argv)
    if args.cmd == "editor":
        try:
            if args.what == "status":
                rep = editor_status()
            elif args.what == "map":
                rep = editor_add_map(args.donor, args.name)
            elif args.what == "item":
                rep = editor_add_item(int(args.donor), args.name)
            elif args.what == "chest":
                rep = editor_add_chest(int(args.donor), int(args.name or 1), args.gold, args.coins)
            else:
                rep = editor_add_monster(int(args.donor), args.name)
        except Exception as exc:  # noqa: BLE001  (one readable line for the editor's status bar)
            print(f"error: {exc}", file=sys.stderr)
            return 1
        print(json.dumps(rep, ensure_ascii=False))
        return 0
    if args.cmd == "sites":
        for space, sp in SPACES.items():
            print(f"{space} (retail {sp['retail']}):")
            for addr, kind, what in sp["sites"]:
                print(f"  {addr:#x} {kind:6} {what}")
        return 0
    if args.cmd == "add-map":
        rep = add_map(args.donor, args.name, args.mod, args.code)
    elif args.cmd == "add-item":
        rep = add_item(args.donor_row, args.name, args.mod, args.code)
    else:
        rep = add_monster(args.donor_row, args.name, args.mod, args.code)
    print(json.dumps(rep, indent=1, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
