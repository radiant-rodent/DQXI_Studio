#!/usr/bin/env python3
"""Dump the GPU state of a 2D-mode field scene, to read how the game orders map chips against characters.

Boots the 2D test save (user_citra_2d, Cobblestone church b011_105a: the priest stands behind the altar, the hero
in front of it) with no changes (test mod only), closes the welcome windows and dumps linear RAM (0x30000000, PICA
command lists and most vertex buffers) and VRAM (0x1F000000) to out/emu/probe/<name>/.

    python -m tools.emu.depth2d_probe [--save user_citra_2d] [--walk D:1.5]

--walk DIR:SECONDS walks the hero with the circle pad before the dump (scrolls the camera for a second sample);
--walk DOWN:FRAMES (UP / LEFT / RIGHT) holds the D-pad instead (the circle pad did not move the hero in the church).

Decode afterwards with tools/emu/pica_draws.py (draw calls) and the vertex buffers they point at.
"""
from __future__ import annotations

import argparse
import json
import time

from tools.emu.event2d_probe import build
from tools.emu.level_probe import OUT, run_probe

LINEAR = (0x30000000, 0x38000000)
VRAM = (0x1F000000, 0x1F600000)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--save", default="user_citra_2d")
    ap.add_argument("--walk", default="", help="DIR:SECONDS, e.g. D:1.5, before the dump")
    a = ap.parse_args()
    name = f"depth2d_{int(time.time()) % 100000}"
    mod = build(name, "baseline")
    out = OUT / name
    actions = [("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 2.0)]
    if a.walk:
        direction, amount = a.walk.split(":")
        if direction.upper() in ("DOWN", "UP", "LEFT", "RIGHT"):
            actions.append((direction.upper(), int(amount), 3.0))
        else:
            actions.append((f"WALK:{direction}", float(amount), 1.5))
    last = f"act{len(actions) - 1}"

    def hook(run, stage):
        if stage != last:
            return
        for (lo, hi), fname in ((LINEAR, "ram_30000000.bin"), (VRAM, "vram_1f000000.bin")):
            chunks = [run.emu.read(addr, 0x10000) or bytes(0x10000) for addr in range(lo, hi, 0x10000)]
            (out / fname).write_bytes(b"".join(chunks))

    report = run_probe(name, mod, attempts=2, save=a.save, actions=actions, hook=hook)
    print(json.dumps({k: report.get(k) for k in ("name", "screenshot", "action_shots", "crash", "attempts", "ok")}, indent=1))
    return 0 if report.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
