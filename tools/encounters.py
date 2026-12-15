#!/usr/bin/env python3
"""Export gamecmn/encount_table as the Level Editor's encounter list: game_assets/maps/encounters.json.

Row layout (96 bytes), read from the game code (docs/reference/ENCOUNTERS.md):

* +0x00 .. +0x3B: six roaming slots of 10 bytes. 0x62D814 picks one by weight as Group 1 of the battle:
  u16 monster (row of gamecmn/enemy_base, 0xFFFF empty), u8 +2 / u8 +3 Group 1 count min..max (the code requires
  0 < +2 <= +3), four u8 weights +4..+7 for rolling total battle groups (1, 2, 3, or 4; at least one must be non-zero;
  0x39D1BC / 0x39CBBC), u8 +8 spawn weight, and u8 +9 0x40 filler.
* +0x3C .. +0x59: five backup companion slots of 6 bytes (u16 monster, u8 min, u8 max, u8 weight, 0x40 filler).
  When a battle rolls 2..4 groups, 3D pulls nearby roaming monsters within 5 m first (0x39CD34), then both 3D
  (0x39D074) and 2D (0x39C954) fill any remaining groups from these five slots by weight.
* +0x5C: u32 encounter id. Rows are sorted by it; 0x2D71AC binary-searches it. Level records name rows by this id.

    python -m tools.encounters
"""
from __future__ import annotations

import json
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "game_data" / "packs" / "gamecmn" / "encount_table.bxon"
OUT = ROOT / "game_assets" / "maps" / "encounters.json"
ROW = 96
BASE = 0x2C


def rows(raw: bytes) -> list[dict]:
    count = struct.unpack_from("<I", raw, 0x20)[0]
    out = []
    for i in range(count):
        b = BASE + i * ROW
        slots = []
        for s in range(6):
            o = b + s * 10
            monster = struct.unpack_from("<H", raw, o)[0]
            if monster == 0xFFFF:
                continue
            slots.append({"slot": s, "monster": monster, "min": raw[o + 2], "max": raw[o + 3],
                          "cond": list(raw[o + 4:o + 8]), "weight": raw[o + 8]})
        extra = []
        for s in range(5):
            o = b + 0x3C + s * 6
            monster = struct.unpack_from("<H", raw, o)[0]
            if monster != 0xFFFF:
                extra.append({"monster": monster, "bytes": list(raw[o + 2:o + 5])})
        out.append({"id": struct.unpack_from("<I", raw, b + 0x5C)[0], "row": i, "offset": b,
                    "slots": slots, "extra": extra})
    return out


OVERRIDES = ROOT / "editor_projects" / "encounter_tables.json"
EMPTY_SLOT = bytes([0xFF, 0xFF, 1, 1, 0, 0, 0, 0, 0, 0x40])
EMPTY_COMPANION = bytes([0xFF, 0xFF, 1, 1, 0, 0x40])


def apply_overrides(raw: bytes, overrides: dict) -> bytes:
    """Write Level Editor group edits (`editor_projects/encounter_tables.json`) into encount_table bytes.

    Each entry under `rows[id]` may be either:
    - a list of up to 6 main slot dicts (`{monster, min, max, cond: [4 weights], weight}`) — legacy format, keeps
      retail backup companions at +0x3C..+0x59 intact; or
    - a dict `{"slots": [...], "companions": [...]}` updating main slots and/or up to 5 backup companion slots
      (`{monster, min, max, weight}` or `{monster, bytes: [min, max, weight]}`).
    """
    blob = bytearray(raw)
    count = struct.unpack_from("<I", blob, 0x20)[0]
    by_id = {struct.unpack_from("<I", blob, BASE + i * ROW + 0x5C)[0]: i for i in range(count)}
    for key, entry in (overrides.get("rows") or {}).items():
        row = by_id.get(int(key))
        if row is None:
            raise ValueError(f"encounter group {key} is not in encount_table")
        if isinstance(entry, list):
            slots, companions = entry, None
        elif isinstance(entry, dict):
            slots = entry.get("slots")
            companions = entry.get("companions")
        else:
            raise ValueError(f"encounter group {key}: expected list or object")

        b = BASE + row * ROW
        if slots is not None:
            if len(slots) > 6:
                raise ValueError(f"encounter group {key}: {len(slots)} slots, the row holds 6")
            for s in range(6):
                o = b + s * 10
                if s >= len(slots):
                    blob[o:o + 10] = EMPTY_SLOT
                    continue
                sl = slots[s]
                lo, hi, weight = int(sl["min"]), int(sl["max"]), int(sl["weight"])
                cond = [int(c) & 0xFF for c in (sl.get("cond") or [1, 0, 0, 0])][:4]
                while len(cond) < 4:
                    cond.append(0)
                if not (0 < lo <= hi <= 255) or not 0 <= weight <= 255 or not any(cond):
                    raise ValueError(f"encounter group {key} slot {s}: the game skips it (needs 0 < min <= max, a group-count weight)")
                struct.pack_into("<H", blob, o, int(sl["monster"]) & 0xFFFF)
                blob[o + 2:o + 10] = bytes([lo, hi, *cond, weight, 0x40])

        if companions is not None:
            if len(companions) > 5:
                raise ValueError(f"encounter group {key}: {len(companions)} companions, the row holds 5")
            for s in range(5):
                o = b + 0x3C + s * 6
                if s >= len(companions):
                    blob[o:o + 6] = EMPTY_COMPANION
                    continue
                comp = companions[s]
                raw_bytes = comp.get("bytes")
                lo = int(comp["min"] if "min" in comp else (raw_bytes[0] if raw_bytes else 1))
                hi = int(comp["max"] if "max" in comp else (raw_bytes[1] if raw_bytes and len(raw_bytes) > 1 else lo))
                weight = int(comp["weight"] if "weight" in comp else (raw_bytes[2] if raw_bytes and len(raw_bytes) > 2 else 1))
                if not (0 < lo <= hi <= 255) or not 0 <= weight <= 255:
                    raise ValueError(f"encounter group {key} companion {s}: invalid min..max ({lo}..{hi}) or weight ({weight})")
                struct.pack_into("<HBBBB", blob, o, int(comp["monster"]) & 0xFFFF, lo, hi, weight, 0x40)
    return bytes(blob)


ENC_KINDS = ("monster_zone", "monster_spawn", "encounter_area")
SCAN_DIRS = ("level3d", "level2d", "script", "fieldcmn", "gamecmn", "battlecmn", "divecmn", "syscmn", "param")


def usage(ids: set[int]) -> tuple[dict[int, dict], set[int]]:
    """Per id: how many 3D level records name it and in which levels (game_assets/maps/*/scene.json), and the set
    of ids that appear as an aligned u32 in any other game file (2D levels, scripts, tables)."""
    used: dict[int, dict] = {}
    for scene in sorted((ROOT / "game_assets" / "maps").glob("*/scene.json")):
        doc = json.loads(scene.read_text(encoding="utf-8"))
        for obj in doc.get("objects", []):
            if obj.get("kind") not in ENC_KINDS:
                continue
            for prop in obj.get("props", []):
                v = prop.get("value")
                if prop.get("name", "").startswith("story ") and v in ids:
                    u = used.setdefault(v, {"records": 0, "levels": []})
                    u["records"] += 1
                    if doc["id"] not in u["levels"]:
                        u["levels"].append(doc["id"])
    elsewhere: set[int] = set()
    big = {i for i in ids if i >= 1000}
    for sub in SCAN_DIRS:
        for path in (ROOT / "game_data" / "packs" / sub).rglob("*"):
            if not path.is_file() or path.name == "encount_table.bxon":
                continue
            data = path.read_bytes()
            data = data[:len(data) - len(data) % 4]
            elsewhere.update(v for (v,) in struct.iter_unpack("<I", data) if v in big)
    return used, elsewhere


def main() -> int:
    data = rows(SRC.read_bytes())
    ids = {r["id"] for r in data}
    used, elsewhere = usage(ids)
    for r in data:
        u = used.get(r["id"])
        r["records"] = u["records"] if u else 0
        r["levels"] = u["levels"] if u else []
        # free = no file of the game names it: a group the Level Editor may take over for a one-spot copy
        r["free"] = r["id"] >= 1000 and r["id"] not in elsewhere and not u
    OUT.write_text(json.dumps({"format": "DQXI_ENCOUNTERS", "source": "gamecmn/encount_table.bxon",
                               "row_size": ROW, "rows": data}, ensure_ascii=False), encoding="utf-8")
    print(f"{len(data)} encounter rows ({sum(r['free'] for r in data)} free) -> {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
