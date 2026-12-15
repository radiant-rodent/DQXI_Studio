#!/usr/bin/env python3
"""Clone a level under another level_map name so it can be edited on its own (docs/reference/LEVEL_FORMAT.md, new map ids).

A PACK member is found by a 64-bit FNV-1 hash of its name (``h = (h * 0x100000001B3) ^ byte`` from ``0xCBF29CE484222325``; found by
matching the three members of ``3d/bg/b002_105a.pack``); the hash table follows the offset table at 0x18 + 4 * count. The bg pack's members are
named after the level, so cloning renames the member names (same length: the names are NUL padded in a fixed field) and rewrites the hashes.
level3d / level2d packs use name-independent member names and are copied as they are.

    python -m tools.new_map b002_105a z006_002a <mod dir> [--bch model.bch]      # writes <mod>/romfs/{level3d,level2d,3d/bg}/z006_002a.pack
"""
from __future__ import annotations

import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))


def fnv1_64(name: str) -> int:
    h = 0xCBF29CE484222325
    for c in name.encode():
        h = ((h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF) ^ c
    return h


def rename_members(pack: bytes, old: str, new: str) -> bytes:
    """Rename the members of a PACK / PACA (compressed packs are decompressed, renamed and recompressed) and rewrite their hashes."""
    if len(old) != len(new):
        raise ValueError("the new level name must have the same length as the old one")
    from tools import pack as packlib

    p = packlib.Pack.parse(pack)
    hashes = b""
    for e in p.entries:
        e.name = e.name.replace(old, new)
        raw = bytearray(e.raw_header)
        end = raw.index(0, 8) if 0 in raw[8:] else len(raw)
        raw[8:end] = e.name.encode()
        e.raw_header = bytes(raw)
        hashes += struct.pack("<Q", fnv1_64(e.name))
    p.hashes = hashes
    p.raw = b""      # force a fresh layout: the in-place path would keep the old names and hashes
    p.orig = b""
    return p.build()


def clone(src: str, dst: str, mod: Path, bch: Path | None = None) -> list[Path]:
    """Write the three packs of ``src`` under ``dst`` into ``mod``; ``bch`` (an imported / edited model) replaces the background model."""
    out = []
    romfs = ROOT / "game_data" / "romfs"
    for rel, rename in ((f"level3d/{src}.pack", False), (f"level2d/{src}.pack", False), (f"3d/bg/{src}.pack", True)):
        source = romfs / rel
        if not source.is_file():
            continue
        data = source.read_bytes()
        if rename:
            data = rename_members(data, src, dst)
        target = mod / "romfs" / rel.replace(src, dst)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
        if rename and bch is not None:
            from tools.patch_asset import rebuild_pack

            rebuild_pack(target, f"{dst}.bch", bch, target)
        out.append(target)
    out.append(copy_level_map_row(src, dst, mod))
    return out


def _member(pack_path: Path, member: str) -> bytes | None:
    from tools import pack as packlib

    if not pack_path.is_file():
        return None
    p = packlib.Pack.parse(pack_path.read_bytes())
    return next((e.data for e in p.entries if e.name == member), None)


def copy_level_map_row(src: str, dst: str, mod: Path) -> Path:
    """Give the slot ``dst`` the ``syscmn/level_map`` row of ``src`` (28 bytes; only the name pointer at +0 stays the slot's).

    The row holds the map type at +6 (town / dungeon / field ...: whether monsters appear, which camera) and the region at +4
    (which ``param/region/r<N>/npc_list`` and ``npc_ie`` the level's characters come from). Without it a clone behaves like
    the slot's old area (a dungeon clone needed the sewer's row, emulator-checked). Builds on the mod's
    level_map when one is staged, so earlier clones keep their rows."""
    import struct

    from tools.export_mod import stage_member

    raw = _member(mod / "romfs" / "syscmn.pack", "level_map.bxon") or (ROOT / "game_data" / "packs" / "syscmn" / "level_map.bxon").read_bytes()
    lm = bytearray(raw)

    def row_of(name: str) -> int:
        for i in range((len(lm) - 0x2C) // 28):
            base = 0x2C + i * 28
            at = (base + struct.unpack_from("<I", lm, base)[0]) & 0xFFFFFFFF
            if at < len(lm) and lm[at:at + 24].split(b"\0")[0].decode("ascii", "replace") == name:
                return i
        raise SystemExit(f"{name} has no row in syscmn/level_map")

    s, d = 0x2C + row_of(src) * 28, 0x2C + row_of(dst) * 28
    lm[d + 4:d + 28] = lm[s + 4:s + 28]
    work = ROOT / "build" / "new_map"
    work.mkdir(parents=True, exist_ok=True)
    out = work / "level_map.bxon"
    out.write_bytes(bytes(lm))
    stage_member("syscmn.pack", "level_map.bxon", out, mod, work_dir=work / "staged")
    # the Level Editor reads level types and regions from the retail tables; this file tells it what the mod changed
    import json

    ov_path = ROOT / "editor_projects" / "level_map_overrides.json"
    ov_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        ov = json.loads(ov_path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        ov = {}
    ov[dst] = {"source": src, "region": lm[d + 4], "map_type": lm[d + 6]}
    ov_path.write_text(json.dumps(ov, indent=1), encoding="utf-8")
    return mod / "romfs" / "syscmn.pack"


if __name__ == "__main__":
    args = sys.argv[1:]
    model = None
    if "--bch" in args:
        i = args.index("--bch")
        model = Path(args[i + 1])
        del args[i:i + 2]
    for p in clone(args[0], args[1], Path(args[2]), model):
        print(p)
