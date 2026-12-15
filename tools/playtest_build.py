#!/usr/bin/env python3
"""Test builds with playtest shortcuts (docs/agents/EDITOR_GAPS_PLAN.md 6.3).

Copies ``mod/`` into a separate test folder (default ``build/test_mod``) and applies test-only switches there, so a
switch can never end up in the real mod:

* ``--level L --at x,y,z``: every arrival point (``+0x1B8`` locator record) of level L moves to that spot, and every
  exit of the entry level (default ``b002_101a``, the Heliodor church where the test save stands) leads to L. Walking
  out of the church then lands next to the object you picked.
* ``--only-monster ROW``: the encounter groups level L uses spawn only that monster (enemy_base row).
* ``--only-skill ROW:SKILL``: every action pool entry of monster ROW becomes that skill.
* ``--weapon ITEMROW``: every weapon row of the same kind (icon prefix, e.g. ``w_swd``) shows that item's models, so the
  save's equipped weapon looks like it.

    python -m tools.playtest_build --level d020_003a --at 1,0,2 [--only-monster 400] [--only-skill 400:794] [--weapon 1234]
"""
from __future__ import annotations

import argparse
import json
import shutil
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

PACKS = ROOT / "game_data" / "packs"
ENTRY = "b002_101a"


def current(mod: Path, pack_rel: str, member: str, retail: Path) -> bytes:
    """A pack member as the mod has it (else retail)."""
    from tools import pack

    p = mod / "romfs" / pack_rel
    if p.is_file():
        for e in pack.Pack.parse(p.read_bytes()).entries:
            if e.name == member:
                return bytes(e.data)
    return retail.read_bytes()


def stage(mod: Path, pack_rel: str, member: str, data: bytes) -> None:
    from tools.export_mod import stage_member

    work = ROOT / "build" / "test_staged"
    work.mkdir(parents=True, exist_ok=True)
    f = work / f"{pack_rel.replace('/', '_')}_{member}"
    f.write_bytes(data)
    stage_member(pack_rel, member, f, mod, work_dir=work)


def map_id(level: str) -> int:
    lm = (PACKS / "syscmn" / "level_map.bxon").read_bytes()
    for i in range(1454):
        b = 0x2C + i * 28
        at = (b + struct.unpack_from("<I", lm, b)[0]) & 0xFFFFFFFF
        if at < len(lm) and lm[at:at + 24].split(b"\0")[0].decode("ascii", "replace") == level:
            return i
    raise SystemExit(f"{level} has no level_map row")


def objects(raw: bytes) -> list[dict]:
    from tools.map_tool import StructDecoder, candidate_objects

    return candidate_objects(StructDecoder(raw).decode(), raw)


def arrive(mod: Path, level: str, at: list[float], entry: str) -> str:
    rel = f"level3d/{level}.pack"
    raw = bytearray(current(mod, rel, "level3d.bxon", PACKS / "level3d" / level / "level3d.bxon"))
    trig = [o for o in objects(bytes(raw)) if o["kind"] == "trigger" and o.get("field_offsets", {}).get("position")]
    if not trig:
        raise SystemExit(f"{level} has no arrival point (+0x1B8 locator record) to move")
    for o in trig:
        for v, off in zip(at, o["field_offsets"]["position"]):
            struct.pack_into("<f", raw, int(off, 16), v)
    # the locator exits name is the low byte of the record's id word (docs/reference/LEVEL_FORMAT.md, "+0x1B8 triggers are arrival
    # points"). Retail exits use numbers >= 4 for a level's own points; 2 is what an earlier dungeon test used.
    locs = [next(p["value"] for p in o["props"] if p["name"] == "trigger id") & 0xFF for o in trig]
    locator = next((v for v in locs if v >= 4), 2 if 2 in locs else locs[0])
    stage(mod, rel, "level3d.bxon", bytes(raw))
    # the entry level's exits (+0x68 map-jump records) lead to the level
    from tools import level_records as lr

    erel = f"level3d/{entry}.pack"
    eraw = bytearray(current(mod, erel, "level3d.bxon", PACKS / "level3d" / entry / "level3d.bxon"))
    word = (locator << 16) | map_id(level)
    n = 0
    for arr in lr.Level(bytes(eraw)).arrays.values():
        if arr.esize == 24 and arr.parent is not None and arr.parent.esize == 1092:
            if arr.desc - (arr.parent.block + arr.parent_index * arr.parent.esize) == 0x68:
                for k in range(arr.count):
                    struct.pack_into("<I", eraw, arr.block + k * 24 + 0x0C, word)
                    n += 1
    if not n:
        raise SystemExit(f"{entry} has no exit to redirect")
    stage(mod, erel, "level3d.bxon", bytes(eraw))
    return f"{len(trig)} arrival point(s) of {level} at {at}; {n} exit(s) of {entry} lead there (locator {locator})"


def only_monster(mod: Path, level: str, row: int) -> str:
    raw = current(mod, f"level3d/{level}.pack", "level3d.bxon", PACKS / "level3d" / level / "level3d.bxon")
    ids = {p["value"] for o in objects(raw) for p in o.get("props", []) if p["name"].startswith("story ")
           and (p["name"].endswith("· A") or p["name"].endswith("· B")) and p["value"] != 0xFFFFFFFF}
    if not ids:
        raise SystemExit(f"{level} has no encounter ids (monster zones / spawn points)")
    t = bytearray(current(mod, "gamecmn.pack", "encount_table.bxon", PACKS / "gamecmn" / "encount_table.bxon"))
    rows = 0x24 + struct.unpack_from("<I", t, 0x24)[0]
    hit = 0
    for r in range(struct.unpack_from("<I", t, 0x20)[0]):
        base = rows + r * 96
        if struct.unpack_from("<I", t, base + 0x5C)[0] not in ids:
            continue
        hit += 1
        for i in range(6):
            if i == 0:
                struct.pack_into("<HBB4BBB", t, base, row, 1, 2, 3, 2, 0, 0, 3, 0x40)
            else:
                struct.pack_into("<HBB4BBB", t, base + i * 10, 0xFFFF, 0, 0, 0, 0, 0, 0, 0, 0x40)
        for i in range(5):
            mon, lo, hi, w = (row, 1, 1, 2) if i == 0 else (0xFFFF, 0, 0, 0)
            struct.pack_into("<HBBBB", t, base + 0x3C + i * 6, mon, lo, hi, w, 0x40)
    stage(mod, "gamecmn.pack", "encount_table.bxon", bytes(t))
    return f"{hit} encounter group(s) of {level} spawn only monster row {row}"


def only_skill(mod: Path, row: int, skill: int) -> str:
    raw = bytearray(current(mod, "battlecmn.pack", "enemy_action_array.bxon", PACKS / "battlecmn" / "enemy_action_array.bxon"))
    off = 0x24 + struct.unpack_from("<I", raw, 0x24)[0] + row * 8
    cnt, rel = struct.unpack_from("<II", raw, off)
    first = off + 4 + rel
    for i in range(cnt):
        struct.pack_into("<H", raw, first + i * 18, skill)
    stage(mod, "battlecmn.pack", "enemy_action_array.bxon", bytes(raw))
    return f"monster row {row}: all {cnt} pool entries use skill {skill}"


def weapon(mod: Path, item_row: int) -> str:
    from tools.table_edit import Table

    t = Table("syscmn/item.json", current(mod, "syscmn.pack", "item.bxon", PACKS / "syscmn" / "item.bxon"))
    icon = str(t.value(item_row, t.field("icon")))
    if not icon.startswith("w_"):
        raise SystemExit(f"item row {item_row} is not a weapon (icon {icon!r})")
    kind = icon[:5]
    models = {f: t.value(item_row, t.field(f)) for f in ("field_model", "battle_model", "model_variant")}
    n = 0
    for r in range(len(t)):
        if str(t.value(r, t.field("icon"))).startswith(kind):
            for f, v in models.items():
                t.set(r, f, v)
            n += 1
    stage(mod, "syscmn.pack", "item.bxon", bytes(t.raw))
    return f"{n} {kind} rows show item row {item_row}'s models"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--mod", type=Path, default=ROOT / "mod")
    ap.add_argument("--out", type=Path, default=ROOT / "build" / "test_mod")
    ap.add_argument("--level")
    ap.add_argument("--at", help="x,y,z arrival spot in level --level")
    ap.add_argument("--entry", default=ENTRY, help="level whose exits lead to --level (where the test save stands)")
    ap.add_argument("--only-monster", type=int)
    ap.add_argument("--only-skill", help="ROW:SKILL")
    ap.add_argument("--weapon", type=int)
    a = ap.parse_args()
    out, mod = a.out.resolve(), a.mod.resolve()
    if out == mod or mod in out.parents:
        raise SystemExit("the test folder must not be the mod folder")
    if out.exists():
        shutil.rmtree(out)
    if mod.is_dir():
        shutil.copytree(mod, out)
    else:
        (out / "romfs").mkdir(parents=True)
    done = []
    if a.at:
        if not a.level:
            raise SystemExit("--at needs --level")
        done.append(arrive(out, a.level, [float(v) for v in a.at.split(",")], a.entry))
    if a.only_monster is not None:
        if not a.level:
            raise SystemExit("--only-monster needs --level")
        done.append(only_monster(out, a.level, a.only_monster))
    if a.only_skill:
        r, s = (int(v) for v in a.only_skill.split(":"))
        done.append(only_skill(out, r, s))
    if a.weapon is not None:
        done.append(weapon(out, a.weapon))
    (out / "TEST_BUILD.json").write_text(json.dumps({"switches": done}, indent=1), encoding="utf-8")
    for d in done:
        print(d)
    print(f"test build in {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
