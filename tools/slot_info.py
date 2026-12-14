#!/usr/bin/env python3
"""How safe each level slot is to take over for a new map (docs/EDITOR_GAPS_PLAN.md 2.1).

LayeredFS can only replace files, so a new level takes over an existing slot. A good slot:

* has its own ``3d/bg/<slot>`` pack (otherwise the background comes from the ``a`` variant's pack);
* is reached by no exit of another level (nothing in the game walks into it);
* is named by no area script (no ``map_id == <id>`` check: no story event runs there);
* is not already taken by the mod (``editor_projects/level_map_overrides.json``).

Writes ``game_assets/maps/slot_info.json``: ``{level: {"map_id", "own_bg", "exits_in", "script_checks", "taken", "free"}}``.
The Level Editor's "Clone level into slot" list sorts free slots first and says why the others are risky.

    python -m tools.slot_info
"""
from __future__ import annotations

import json
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MAPS = ROOT / "game_assets" / "maps"
OUT = MAPS / "slot_info.json"


def build() -> dict:
    links = json.loads((MAPS / "script_links.json").read_text(encoding="utf-8"))["levels"]
    by_id = {v["map_id"]: k for k, v in links.items() if isinstance(v.get("map_id"), int)}
    exits_in: Counter = Counter()
    for scene in MAPS.glob("*/scene.json"):
        try:
            objs = json.loads(scene.read_text(encoding="utf-8")).get("objects", [])
        except ValueError:
            continue
        for o in objs:
            if o.get("kind") != "exit":
                continue
            dest = next((p["value"] for p in o.get("props", []) if p["name"] == "destination map"), None)
            if dest in by_id and by_id[dest] != scene.parent.name:
                exits_in[by_id[dest]] += 1
    try:
        taken = set(json.loads((ROOT / "editor_projects" / "level_map_overrides.json").read_text(encoding="utf-8")))
    except (OSError, ValueError):
        taken = set()
    bg = ROOT / "game_data" / "packs" / "3d" / "bg"
    out = {}
    for level, v in sorted(links.items()):
        info = {
            "map_id": v.get("map_id"),
            "own_bg": (bg / level).is_dir(),
            "exits_in": exits_in.get(level, 0),
            "script_checks": len(v.get("mentions") or []),
            "taken": level in taken,
        }
        info["free"] = info["own_bg"] and not info["exits_in"] and not info["script_checks"] and not info["taken"]
        out[level] = info
    return out


def main() -> int:
    info = build()
    OUT.write_text(json.dumps(info, indent=0), encoding="utf-8")
    print(f"{sum(1 for v in info.values() if v['free'])} free of {len(info)} slots -> {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
