#!/usr/bin/env python3
"""Which levels place each character row of each region (docs/agents/EDITOR_GAPS_PLAN.md 3.1).

A character (actor record) names a row of its level's region table ``param/region/r<N>/npc_list`` by entity id; the level's
region is byte +4 of its ``syscmn/level_map`` row. A row that no level places is free to become a new character (new model
variant, new talk tree), as row 79 of region 1 did in a test. Scripts can still spawn characters by id; those uses are
not indexed, so "unused" means "no level record places it".

Writes ``game_assets/maps/npc_usage.json``: ``{"<region>": {"<row>": ["level", ...]}}``.

    python -m tools.npc_usage
"""
from __future__ import annotations

import json
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MAPS = ROOT / "game_assets" / "maps"


def level_regions() -> dict[str, int]:
    lm = (ROOT / "game_data" / "packs" / "syscmn" / "level_map.bxon").read_bytes()
    out = {}
    for i in range(1454):
        b = 0x2C + i * 28
        at = (b + struct.unpack_from("<I", lm, b)[0]) & 0xFFFFFFFF
        if at < len(lm):
            name = lm[at:at + 24].split(b"\0")[0].decode("ascii", "replace")
            if name:
                out[name] = lm[b + 4]
    return out


def build() -> dict:
    regions = level_regions()
    try:
        regions.update({k: v["region"] for k, v in json.loads((ROOT / "editor_projects" / "level_map_overrides.json").read_text(encoding="utf-8")).items()
                        if "region" in v})
    except (OSError, ValueError):
        pass
    use: dict[str, dict[str, list[str]]] = {}
    for scene in sorted(MAPS.glob("*/scene.json")):
        level = scene.parent.name
        region = regions.get(level, regions.get(level[:-1] + "a"))
        if region is None:
            continue
        try:
            objs = json.loads(scene.read_text(encoding="utf-8")).get("objects", [])
        except ValueError:
            continue
        for o in objs:
            if o.get("kind") != "actor":
                continue
            props = {p["name"]: p["value"] for p in o.get("props", [])}
            if "entity id" not in props:
                continue
            rows = use.setdefault(str(region), {})
            lst = rows.setdefault(str(props["entity id"]), [])
            if level not in lst:
                lst.append(level)
    return use


def main() -> int:
    use = build()
    out = MAPS / "npc_usage.json"
    out.write_text(json.dumps(use), encoding="utf-8")
    print(f"{sum(len(v) for v in use.values())} placed character rows in {len(use)} regions -> {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
