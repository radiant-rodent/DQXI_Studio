#!/usr/bin/env python3
"""Which retail levels use each fieldcmn/fixed_drop_param row ("drop row" of chests, pots, drawers ...).

A row is also the container's "opened" bit in the save, so two containers on one row share their contents AND their
opened state. The Loot editor reads this list to never hand out a row another room uses
(game_assets/maps/drop_row_users.json: {"rows": {"162": ["b005_101a", "b005_101b", "b005_101c"]}}).

    python -m tools.drop_row_users
"""
from __future__ import annotations

import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MAPS = ROOT / "game_assets" / "maps"
OUT = MAPS / "drop_row_users.json"


def _walk(node, level: str, users: dict[int, set[str]]) -> None:
    if isinstance(node, dict):
        props = node.get("props")
        if isinstance(props, list):
            for p in props:
                if isinstance(p, dict) and p.get("name") == "drop row":
                    v = p.get("value")
                    if isinstance(v, int) and 0 <= v < 0xFFFF:
                        users.setdefault(v, set()).add(level)
        for v in node.values():
            _walk(v, level, users)
    elif isinstance(node, list):
        for v in node:
            _walk(v, level, users)


def build() -> dict:
    users: dict[int, set[str]] = {}
    for f in sorted(MAPS.glob("*/scene*.json")):
        _walk(json.loads(f.read_text(encoding="utf-8")), f.parent.name, users)
    doc = {"format": "DQXI_DROP_ROW_USERS", "rows": {str(r): sorted(u) for r, u in sorted(users.items())}}
    OUT.write_text(json.dumps(doc, indent=0), encoding="utf-8")
    return doc


if __name__ == "__main__":
    d = build()
    print(f"{len(d['rows'])} rows used -> {OUT.relative_to(ROOT)}")
