#!/usr/bin/env python3
"""Generic member-staging emulator probe (save ``user_heliodor``, Heliodor church).

    python -m tools.emu.stage_probe NAME pack.pack:member=file [...] [--actions "B:3:1,WALK:D:0.5:0.5,A:3:1"] [--dir mod_dir]

``--dir`` adds every file under <dir>/romfs as is (already-built packs). Screenshots + report in out/emu/probe/NAME.
"""
from __future__ import annotations

import json
import shutil
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from tools.emu import level_probe as P  # noqa: E402


def parse_actions(text: str):
    out = []
    for part in filter(None, text.split(",")):
        bits = part.split(":")
        if bits[0] == "WALK":
            out.append((f"WALK:{bits[1]}", float(bits[2]), float(bits[3])))
        else:
            out.append((bits[0], int(bits[1]), float(bits[2])))
    return out


def build(name: str, members: list[tuple[str, str, Path]], dirs: list[Path], code_hook=None) -> Path:
    from tests.emu import runner as R
    from tools.export_mod import stage_member

    out = P.OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
    for d in dirs:
        for f in (d / "romfs").rglob("*"):
            if f.is_file():
                t = ws / "romfs" / f.relative_to(d / "romfs")
                t.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(f, t)
    for pack, member, f in members:
        stage_member(pack, member, f, ws, work_dir=out / "staged")
    R.export(ws, out / "export", "bin")
    return out / "export" / "luma"


def screen_state(run) -> str:
    raw = run.emu.screen_rgb()
    if not raw:
        return "none"
    w, h, d = raw
    lum = lambda x, y: sum(d[(y * w + x) * 3:(y * w + x) * 3 + 3]) // 3
    border = max(sum(lum(x, y) > 200 for x in range(50, 350, 2)) / 150 for y in range(150, 161))
    top = sum(lum(x, y) > 20 for x in range(0, 400, 8) for y in range(0, 240, 8)) / (50 * 30)
    inner = sum(lum(x, y) for x in range(60, 340, 8) for y in range(185, 215, 6)) / (35 * 5)
    if border > 0.8 and top < 0.2:
        return "recap"
    if border > 0.8 and inner < 50:
        return "talk"
    if top > 0.3:
        return "field"
    return "loading"


def fast_run(name: str, luma: Path, actions, save: str = "user_heliodor") -> dict:
    """Boot, skip to the field and play ``actions`` with no fixed long waits; times every phase."""
    from tests.emu import runner as R

    extras, _ = R.load_emu_modules()
    out = P.OUT / name
    rep: dict = {"name": name, "t": {}}
    t0 = time.time()
    mark = lambda k: rep["t"].__setitem__(k, round(time.time() - t0, 1))
    if R.rpc_port_in_use():
        R._wait_emulator_free(120, stable=2)
    with R.Run(extras, luma, save=save, out=out) as run:
        mark("boot")
        ok, why = P._skip_to_title(run, 90)
        mark("title")
        if not ok:
            rep["error"] = why
            return rep
        run.start_textlog()
        run.tap("A", settle=0.8)            # Continue
        run.tap("A", settle=0.8)            # slot 1 (the list is up by then)
        # visual state machine (the text log records nothing with the English patch):
        #   recap prompt  = white-framed box on a black top screen          -> B ("no")
        #   priest's line = framed message box with a dark inside, lit scene -> B (closes it)
        #   free field    = no message-box border                           -> done (no more presses: B jumps)
        t1 = time.time()
        seen_field = False
        while time.time() - t1 < 40:
            st = screen_state(run)
            if st == "recap" or st == "talk":
                run.tap("B", settle=0.35)
                seen_field |= st == "talk"
            elif st == "field" and seen_field:
                break
            elif st == "field" and time.time() - t1 > 12:
                break
            else:
                time.sleep(0.25)
        mark("field")
        shots = []
        for n, (button, frames, settle) in enumerate(actions):
            if button.startswith("WALK:"):
                run.emu.walk(button[5:], float(frames))
                time.sleep(settle)
            elif button == "WAIT":          # game seconds
                run.emu.wait_game(run.emu.game_time() + settle)
            else:
                run.tap(button, frames=frames, settle=settle)
            if run.emu.crashed():
                rep["crash"] = run.emu.crashed()
                break
            shots.append(str(run.shot(f"act{n}.png")))
        mark("actions")
        rep["action_shots"] = shots
    (out / "report.json").write_text(json.dumps(rep, indent=1), encoding="utf-8")
    return rep


def main() -> int:
    args = sys.argv[1:]
    name = args.pop(0) + f"_{int(time.time()) % 100000}"
    actions, dirs, members = [], [], []
    while args:
        a = args.pop(0)
        if a == "--actions":
            actions = parse_actions(args.pop(0))
        elif a == "--dir":
            dirs.append(Path(args.pop(0)))
        else:
            left, f = a.split("=", 1)
            pack, member = left.split(":", 1)
            members.append((pack, member, Path(f)))
    t_start = time.time()
    luma = build(name, members, dirs)
    print(f"build+export {time.time() - t_start:.1f}s")
    rep = fast_run(name, luma, actions)
    print(json.dumps({k: rep.get(k) for k in ("name", "t", "crash", "error")}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
