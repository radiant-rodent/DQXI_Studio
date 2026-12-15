#!/usr/bin/env python3
"""GPU capture of 2D light effects, to read each .bspa layer's blend mode (docs/reference/MAP2D_EFFECTS.md).

Boots the 2D test save (Cobblestone church b011_105a) with copies of the church's ray record (+0x178) turned into
other effect kinds (sprite id = 396 + sheet number - 800, sheet letter a, time 3 = always) side by side in the
aisle, and dumps linear RAM + VRAM like depth2d_probe. Decode with tools/emu/pica_vertices.py: every draw records
its blend factors and texture size, which tells the sheets apart.

    python -m tools.emu.fxblend_probe [--sheets g0820,g0849,g0843,g0844,g0835] [--night N]

--night N adds an enter event running SetFieldTimeZone(N) (tools/level_events "script" step).
Output: out/emu/probe/fxblend_<n>/ (ram_30000000.bin, vram_1f000000.bin, act*.png, notes.json).
"""
from __future__ import annotations

import argparse
import importlib
import json
import os
import shutil
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from tools import map2d  # noqa: E402
from tools.emu import level_probe as LP  # noqa: E402

LEVELS = ("b011_105a", "b011_105d")
LINEAR = (0x30000000, 0x38000000)
VRAM = (0x1F000000, 0x1F600000)


def build(name: str, sheets: list[str], night: int | None) -> Path:
    from tests.emu import runner as R
    from tools.export_mod import stage_member

    out = LP.OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
    placed = {}
    for level in LEVELS:
        raw = (map2d.DATA / "level2d" / level / "level2d.bxon").read_bytes()
        ray = next(o for o in map2d.objects(level) if o["kind"] == "effect" and o.get("sprite_type") == "g0850")
        ops = []
        for k, sheet in enumerate(sheets):
            x, y = 24 + 6 * k, 33
            ops.append({"op": "duplicate", "offset": ray["record_offset"],
                        "set": {"0": 0xFF, "2": 396 + int(sheet[1:]) - 800, "4": x, "6": y, "12": 0x300}})
            placed[sheet] = [x, y]
        patched, _n = map2d.apply_level2d(raw, {"ops": ops})
        edited = out / "edited" / f"{level}.bxon"
        edited.parent.mkdir(parents=True, exist_ok=True)
        edited.write_bytes(patched)
        stage_member(f"level2d/{level}.pack", "level2d.bxon", edited, ws, work_dir=out / "staged")
    if night is not None:
        events = out / "events"
        events.mkdir()
        doc = {"events": [{"name": "night", "trigger": {"kind": "enter"}, "only_if": [],
                           "steps": [{"do": "script", "code": f"SetFieldTimeZone({night});"}]}],
               "conditions": [], "exits": []}
        for lv in LEVELS:
            (events / f"{lv}.json").write_text(json.dumps(doc), encoding="utf-8")
        os.environ["LEVEL_EVENTS_DIR"] = str(events)
        import tools.level_events as LE
        LE = importlib.reload(LE)
        LE.build(LEVELS[0], ws, stage=True)
    R.export(ws, out / "export", "bin")
    (out / "notes.json").write_text(json.dumps({"placed": placed, "night": night}, indent=1), encoding="utf-8")
    return out / "export" / "luma"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--sheets", default="g0820,g0849,g0843,g0844,g0835")
    ap.add_argument("--night", type=int, default=None)
    a = ap.parse_args()
    name = f"fxblend{'_n' + str(a.night) if a.night is not None else ''}_{int(time.time()) % 100000}"
    mod = build(name, a.sheets.split(","), a.night)
    out = LP.OUT / name
    actions = [("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 2.0)]
    last = f"act{len(actions) - 1}"

    def hook(run, stage):
        if stage != last:
            return
        for (lo, hi), fname in ((LINEAR, "ram_30000000.bin"), (VRAM, "vram_1f000000.bin")):
            chunks = [run.emu.read(addr, 0x10000) or bytes(0x10000) for addr in range(lo, hi, 0x10000)]
            (out / fname).write_bytes(b"".join(chunks))

    report = LP.run_probe(name, mod, attempts=2, save="user_citra_2d", actions=actions, hook=hook)
    print(json.dumps({k: report.get(k) for k in ("name", "action_shots", "crash", "ok")}, indent=1))
    return 0 if report.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
