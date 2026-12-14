#!/usr/bin/env python3
"""Emulator proof for the 2D-mode settings of the Level card (tools/level_music.py 2D backdrops,
tools/level_map_image.py --mode 2d).

Boots the 2D-mode test save (``user_citra_2d``, Cobblestone church), test mod only.

    python -m tools.emu.bg2d_probe battle [--bg2d 36]   an enter event starts scenario battle 304 (a Slime) whose 2D
                                                         backdrop byte (+0x2C) is set to --bg2d (3D stage unchanged);
                                                         retail 304 uses 1 (grass). Screenshots of the 2D battle.
    python -m tools.emu.bg2d_probe map                   the Cobblestone town's 2D map (b011_001a_2d) gets a test picture
                                                         (the retail one, colours inverted, with a red cross): the
                                                         church's bottom screen in 2D mode must show it.

Output: out/emu/probe/<name>/ (act*.png).
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import struct
import time
from pathlib import Path

from tools.emu.level_probe import OUT, run_probe

ROOT = Path(__file__).resolve().parents[2]
LEVELS = ("b011_105a", "b011_105d")
SCENARIO = 304


def build_battle(name: str, bg2d: int) -> Path:
    from tests.emu import runner as R
    from tools.emu.battle_probe import scenario_bytes
    from tools.export_mod import stage_member

    out = OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
    raw = bytearray(scenario_bytes(1))                 # 1x Slime (enemy_base row 1)
    st = 0x24 + struct.unpack_from("<I", raw, 0x24)[0]
    raw[st + SCENARIO * 64 + 0x2C] = bg2d
    sb = out / "edited" / "scenario_battle.bxon"
    sb.parent.mkdir(parents=True, exist_ok=True)
    sb.write_bytes(bytes(raw))
    stage_member("gamecmn.pack", "scenario_battle.bxon", sb, ws, work_dir=out / "staged")
    events = out / "events"
    events.mkdir()
    for lv in LEVELS:
        (events / f"{lv}.json").write_text(json.dumps({"events": [{
            "name": "bg2d probe", "trigger": {"kind": "enter"},
            "steps": [{"do": "fade_in", "frames": 10}, {"do": "battle", "scenario": SCENARIO}]}]}), encoding="utf-8")
    os.environ["LEVEL_EVENTS_DIR"] = str(events)
    import importlib
    import tools.level_events as LE
    LE = importlib.reload(LE)
    LE.build(LEVELS[0], ws, stage=True)
    R.export(ws, out / "export", "bin")
    return out / "export" / "luma"


def build_map(name: str) -> Path:
    from PIL import Image, ImageDraw, ImageOps

    from tests.emu import runner as R
    import tools.level_map_image as M

    out = OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
    cur = out / "retail.png"
    M.get("b011_001a", ROOT / "build" / "__no_mod__", cur, mode="2d")
    img = ImageOps.invert(Image.open(cur).convert("RGB")).convert("RGBA")
    d = ImageDraw.Draw(img)
    d.line((0, 0, img.width, img.height), fill=(255, 0, 0, 255), width=12)
    d.line((0, img.height, img.width, 0), fill=(255, 0, 0, 255), width=12)
    test = out / "test_map.png"
    img.save(test)
    M.set_picture("b011_001a", test, ws, mode="2d")
    R.export(ws, out / "export", "bin")
    return out / "export" / "luma"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("mode", choices=["battle", "map"])
    ap.add_argument("--bg2d", type=int, default=36)
    ap.add_argument("--save", default="user_citra_2d")
    a = ap.parse_args()
    stamp = int(time.time()) % 100000
    if a.mode == "battle":
        name = f"bg2d_battle_{a.bg2d}_{stamp}"
        mod = build_battle(name, a.bg2d)
        actions = [("B", 4, 6.0), ("B", 1, 3.0), ("B", 1, 3.0)]
    else:
        name = f"bg2d_map_{stamp}"
        mod = build_map(name)
        actions = [("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 2.0)]
    report = run_probe(name, mod, attempts=2, save=a.save, actions=actions)
    print(json.dumps({k: report.get(k) for k in ("name", "action_shots", "crash", "ok")}, indent=1))
    return 0 if report.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
