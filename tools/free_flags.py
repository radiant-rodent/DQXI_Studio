#!/usr/bin/env python3
"""Global game flags the retail scripts never read or write, for the event editor's flag picker.

Scans every decompiled area script (``game_assets/scripts/packs/script/*/script.decompiled.nut``) for
``GetGlobalGameFlag(N)`` / ``SetGlobalGameFlag(N, ...)`` with a literal N and writes
``game_assets/maps/free_flags.json``::

    {"max_used": 999, "used": {"12": ["b002", ...]}, "free": [..], "dynamic_calls": 3, "native_note": "..."}

``free`` lists ids up to ``max_used`` that no script names, highest first: the engine itself may still touch a few
flags (natives read flags by number, e.g. the field BGM resolver checks flag words, see ``tools/level_music.py``), so
the editor offers the high ones first and says that they are "not used by any script", not "unused".

    python -m tools.free_flags [--top 20]
"""
from __future__ import annotations

import argparse
import json
import re
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPTS = ROOT / "game_assets" / "scripts" / "packs" / "script"
OUT = ROOT / "game_assets" / "maps" / "free_flags.json"
CALL = re.compile(r"\b(?:Get|Set)GlobalGameFlag\(\s*([^,\)]+)")


def scan() -> dict:
    used: dict[int, set[str]] = defaultdict(set)
    dynamic = 0
    for f in sorted(SCRIPTS.glob("*/script.decompiled.nut")):
        area = f.parent.name
        for m in CALL.finditer(f.read_text(encoding="utf-8", errors="replace")):
            a = m.group(1).strip()
            if a.isdigit():
                used[int(a)].add(area)
            else:
                dynamic += 1
    top = max(used) if used else 0
    free = [i for i in range(top, 0, -1) if i not in used]
    out = {"max_used": top, "used": {str(k): sorted(v) for k, v in sorted(used.items())}, "free": free,
           "dynamic_calls": dynamic,
           "native_note": "ids no area script names; the engine may still use some internally"}
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps(out), encoding="utf-8")
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--top", type=int, default=20)
    a = ap.parse_args()
    out = scan()
    print(json.dumps({"max_used": out["max_used"], "used": len(out["used"]), "free": len(out["free"]),
                      "dynamic_calls": out["dynamic_calls"], "first_free": out["free"][:a.top]}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
