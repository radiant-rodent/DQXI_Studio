#!/usr/bin/env python3
"""Emulator proof that the editor's no-code level events work in 2D mode (Level Editor events, tools/level_events.py).

Boots the 2D-mode test save (``user_citra_2d``, Cobblestone church b011_105a / b011_105d, priest = character 30,
the hero starts in front of him) with the area script b011 rebuilt from a private events folder (the user's
editor_projects/events are not touched), in a test mod only.

    python -m tools.emu.event2d_probe baseline   no events: the priest stands at the altar
    python -m tools.emu.event2d_probe enter      enter event (fade in, sepia, 2D shake) + "appears only while flag 653 == 1"
                                                 for the priest (the flag is 0): sepia screen, no priest
    python -m tools.emu.event2d_probe talk       talk event on the priest: he turns to the hero (Actor2DTurnTarget),
                                                 the screen turns sepia and he is hidden (ActorSetVisible + Actor2DSetCollide)

Output: out/emu/probe/<name>/ (report.json, field.png, act*.png).
"""
from __future__ import annotations

import argparse
import importlib
import json
import os
import shutil
import time
from pathlib import Path

from tools.emu.level_probe import OUT, run_probe

LEVELS = ("b011_105a", "b011_105d")
PRIEST = 30
FREE_FLAG = 653          # game_assets/maps/free_flags.json: no retail script uses it, so it is 0


def events_for(mode: str) -> dict:
    if mode == "enter":
        return {"events": [{"name": "probe enter", "trigger": {"kind": "enter"}, "only_if": [],
                            "steps": [{"do": "screen_effect", "effect": 2, "frames": 0},
                                      {"do": "shake", "power": 0.3, "power2d": 4.0, "speed": 5.0, "frames": 30}]}],
                "conditions": [{"actor": PRIEST, "visible_if": [{"flag": FREE_FLAG, "op": "==", "value": 1}]}], "exits": []}
    if mode == "talk":
        return {"events": [{"name": "probe talk", "trigger": {"kind": "talk", "actor": PRIEST}, "only_if": [],
                            "steps": [{"do": "turn", "who": PRIEST, "to": 0},
                                      {"do": "screen_effect", "effect": 2, "frames": 0},
                                      {"do": "wait", "frames": 20},
                                      {"do": "hide", "actor": PRIEST}]}],
                "conditions": [], "exits": []}
    return {"events": [], "conditions": [], "exits": []}


def build(name: str, mode: str, rust: bool = False) -> Path:
    from tests.emu import runner as R

    out = OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
    if mode != "baseline":
        events = out / "events"
        events.mkdir()
        for lv in LEVELS:
            (events / f"{lv}.json").write_text(json.dumps(events_for(mode)), encoding="utf-8")
        os.environ["LEVEL_EVENTS_DIR"] = str(events)
        if rust:
            # RP3e: the same build through the Rust port (`dqxi tool tools.level_events`)
            import subprocess
            from tools import local_paths as LP
            dqxi = LP.REPO / "viewer_rs" / "target" / "release" / "dqxi.exe"
            r = subprocess.run([str(dqxi), "--root", str(LP.REPO), "tool", "tools.level_events", "build", LEVELS[0],
                                "--stage", "--mod", str(ws)], capture_output=True, text=True, encoding="utf-8")
            if r.returncode:
                raise SystemExit(f"dqxi level_events build failed:\n{r.stdout}{r.stderr}")
            print(r.stdout[:600])
        else:
            import tools.level_events as LE
            LE = importlib.reload(LE)          # EVENTS is read at import time
            print(json.dumps(LE.build(LEVELS[0], ws, stage=True), indent=1)[:600])
    R.export(ws, out / "export", "bin")
    return out / "export" / "luma"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("mode", choices=["baseline", "enter", "talk"])
    ap.add_argument("--save", default="user_citra_2d")
    ap.add_argument("--rust", action="store_true", help="build the events with dqxi (the Rust port) instead of Python")
    a = ap.parse_args()
    name = f"ev2d_{a.mode}{'_rs' if a.rust else ''}_{int(time.time()) % 100000}"
    mod = build(name, a.mode, a.rust)
    # B closes the priest's welcome / save menu; then (talk) A talks to him and the event runs
    actions = [("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 2.0)]
    if a.mode == "talk":
        actions += [("A", 4, 1.5), ("B", 1, 2.0), ("B", 1, 2.0)]
    report = run_probe(name, mod, attempts=2, save=a.save, actions=actions)
    print(json.dumps({k: report.get(k) for k in ("name", "screenshot", "action_shots", "crash", "attempts", "ok")}, indent=1))
    return 0 if report.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
