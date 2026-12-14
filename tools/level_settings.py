#!/usr/bin/env python3
"""Level settings that live outside the level file (docs/EDITOR_GAPS_PLAN.md 2.8 / 2.9).

* **map name** (bottom-screen map title): ``ui/{common_2d,common_2way,common_3d}.pack`` member ``ui_map_param.bxon``. Row N
  = level_map id N; each row has two arrays of floor entries (36 bytes), each with an array of 8-byte
  ``{layout name pointer, map name pointer}`` entries. Names are UTF-16 strings reached by self-relative pointers, so a
  new name of any length is appended to the end of the file and the row's pointers moved to it (the same append-and-repoint
  write the item-name editor uses; the header has no size field). Other rows sharing the old string keep it.
* **region** (byte +4) and **map type** (byte +6) of ``syscmn/level_map.bxon``'s 28-byte row: which ``npc_list`` /
  ``npc_ie`` the level's characters come from, and town / dungeon / field ... (whether monsters appear, which camera).

Edits build on the mod's staged copies, so they stack with earlier ones.

    python -m tools.level_settings get <level> [--mod mod]
    python -m tools.level_settings set <level> [--name "Old Cellar"] [--region 1] [--map-type 3] [--mod mod]
"""
from __future__ import annotations

import argparse
import json
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

UI_PACKS = ("common_2d", "common_2way", "common_3d")
LM_BASE, LM_ROW = 0x2C, 28


def _member(pack_path: Path, member: str) -> bytes | None:
    from tools import pack as packlib

    if not pack_path.is_file():
        return None
    p = packlib.Pack.parse(pack_path.read_bytes())
    return next((e.data for e in p.entries if e.name == member), None)


def level_map_bytes(mod: Path) -> bytes:
    return _member(mod / "romfs" / "syscmn.pack", "level_map.bxon") or (ROOT / "game_data" / "packs" / "syscmn" / "level_map.bxon").read_bytes()


def ui_bytes(mod: Path, pk: str) -> bytes:
    return _member(mod / "romfs" / "ui" / f"{pk}.pack", "ui_map_param.bxon") or _member(ROOT / "game_data" / "romfs" / "ui" / f"{pk}.pack", "ui_map_param.bxon")


def map_id(lm: bytes, level: str) -> int:
    for i in range(1454):
        base = LM_BASE + i * LM_ROW
        at = (base + struct.unpack_from("<I", lm, base)[0]) & 0xFFFFFFFF
        if at < len(lm) and lm[at:at + 24].split(b"\0")[0].decode("ascii", "replace") == level:
            return i
    raise SystemExit(f"{level} has no row in syscmn/level_map")


def _name_pointers(data: bytes, row: int, include_null: bool = False) -> list[tuple[int, int]]:
    """(pointer field, string offset) of every map-name pointer of a ui_map_param row."""
    def u32(o):
        return struct.unpack_from("<I", data, o)[0]

    count, ptr = u32(0x20), u32(0x24)
    if row >= count:
        return []
    rows = (0x24 + ptr) & 0xFFFFFFFF
    rec = rows + row * 24
    out = []
    for half in (0x00, 0x08):                          # two arrays of floors
        n, p = u32(rec + half), u32(rec + half + 4)
        floors = (rec + half + 4 + p) & 0xFFFFFFFF
        for f in range(n if n < 64 else 0):
            fl = floors + f * 36
            m, q = u32(fl + 0x08), u32(fl + 0x0C)
            ents = (fl + 0x0C + q) & 0xFFFFFFFF
            for e in range(m if m < 64 else 0):
                field = ents + e * 8 + 4
                rel = u32(field)
                if rel:
                    out.append((field, (field + rel) & 0xFFFFFFFF))
                elif include_null:
                    out.append((field, 0))
    return out


def _utf16_at(data: bytes, at: int) -> str:
    end = at
    while end + 1 < len(data) and data[end:end + 2] != b"\0\0":
        end += 2
    return data[at:end].decode("utf-16-le", "replace")


def get(level: str, mod: Path) -> dict:
    lm = level_map_bytes(mod)
    i = map_id(lm, level)
    row = LM_BASE + i * LM_ROW
    names = []
    data = ui_bytes(mod, "common_3d")
    for _field, at in _name_pointers(data, i) if data else []:
        n = _utf16_at(data, at)
        if n not in names:
            names.append(n)
    return {"level": level, "map_id": i, "region": lm[row + 4], "map_type": lm[row + 6], "names": names,
            "name": names[0] if names else ""}


def set_name(level: str, name: str, mod: Path, work: Path) -> int:
    from tools.export_mod import stage_member

    i = map_id(level_map_bytes(mod), level)
    changed = 0
    for pk in UI_PACKS:
        data = bytearray(ui_bytes(mod, pk))
        ptrs = _name_pointers(bytes(data), i, include_null=True)
        if not ptrs:
            continue
        while len(data) % 4:
            data += b"@"
        at = len(data)
        payload = name.encode("utf-16-le") + b"\0\0"
        while len(payload) % 4:
            payload += b"@"
        data += payload
        for field, _old in ptrs:
            struct.pack_into("<I", data, field, (at - field) & 0xFFFFFFFF)
        out = work / f"ui_map_param_{pk}.bxon"
        out.write_bytes(bytes(data))
        stage_member(f"ui/{pk}.pack", "ui_map_param.bxon", out, mod, work_dir=work / "staged")
        changed += len(ptrs)
    return changed


def set_row(level: str, mod: Path, work: Path, region: int | None, map_type: int | None) -> dict:
    from tools.export_mod import stage_member

    lm = bytearray(level_map_bytes(mod))
    i = map_id(bytes(lm), level)
    row = LM_BASE + i * LM_ROW
    if region is not None:
        lm[row + 4] = region & 0xFF
    if map_type is not None:
        lm[row + 6] = map_type & 0xFF
    out = work / "level_map.bxon"
    out.write_bytes(bytes(lm))
    stage_member("syscmn.pack", "level_map.bxon", out, mod, work_dir=work / "staged")
    # the Level Editor reads types and regions from the retail tables; this file tells it what the mod changed
    ov_path = ROOT / "editor_projects" / "level_map_overrides.json"
    ov_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        ov = json.loads(ov_path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        ov = {}
    entry = ov.get(level, {})
    entry.update({"region": lm[row + 4], "map_type": lm[row + 6]})
    ov[level] = entry
    ov_path.write_text(json.dumps(ov, indent=1), encoding="utf-8")
    return {"region": lm[row + 4], "map_type": lm[row + 6]}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("cmd", choices=["get", "set"])
    ap.add_argument("level")
    ap.add_argument("--mod", type=Path, default=ROOT / "mod")
    ap.add_argument("--name")
    ap.add_argument("--region", type=int)
    ap.add_argument("--map-type", type=int)
    a = ap.parse_args()
    if a.cmd == "get":
        print(json.dumps(get(a.level, a.mod), ensure_ascii=False))
        return 0
    work = ROOT / "build" / "level_settings" / a.level
    work.mkdir(parents=True, exist_ok=True)
    out = {"level": a.level}
    if a.name is not None:
        if not a.name.strip():
            raise SystemExit("the map name is empty")
        out["name_pointers"] = set_name(a.level, a.name, a.mod, work)
    if a.region is not None or a.map_type is not None:
        out.update(set_row(a.level, a.mod, work, a.region, a.map_type))
    out.update(get(a.level, a.mod))
    print(json.dumps(out, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
