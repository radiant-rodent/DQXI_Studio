"""Start a battle against one chosen monster right after the test save loads, and capture it.

    python -m tools.emu.battle_probe 10 [--name battle_m10] [--save user_heliodor] [--shots 6]

Test mod only (never the real mod/): scenario_battle row 304 gets 1x the given enemy_base row, and the Heliodor
church (b002_101a, where the test save spawns) gets an enter event "fade in, start scenario battle 304" built by
tools/level_events.py from a private events folder. The probe loads the save, waits for the battle, takes
screenshots and dumps linear RAM (0x30000000, the PICA command buffers) to out/emu/probe/<name>/ram_30000000.bin,
so draw state such as the vertex-shader bone matrices can be decoded afterwards.
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import struct
from pathlib import Path

from tools.emu.level_probe import OUT, run_probe

ROOT = Path(__file__).resolve().parents[2]
SCENARIO = 304
CHURCH = "b002_101a"
LINEAR = (0x30000000, 0x38000000)


def scenario_bytes(monster_row: int) -> bytes:
    """Retail scenario_battle with row 304 = 1x monster_row (stage and music stay retail)."""
    raw = bytearray((ROOT / "game_data" / "packs" / "gamecmn" / "scenario_battle.bxon").read_bytes())
    st = 0x24 + struct.unpack_from("<I", raw, 0x24)[0]
    base = st + SCENARIO * 64
    count, rel = struct.unpack_from("<Ii", raw, base)
    assert count >= 1, "scenario_battle 304 has no monster slot"
    struct.pack_into("<HH", raw, base + 4 + rel, monster_row, 256)     # 256 = one monster
    return bytes(raw)


def build(name: str, monster_row: int) -> Path:
    from tests.emu import runner as R
    from tools.export_mod import stage_member

    out = OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
    # scenario battle table
    sb = out / "edited" / "scenario_battle.bxon"
    sb.parent.mkdir(parents=True, exist_ok=True)
    sb.write_bytes(scenario_bytes(monster_row))
    stage_member("gamecmn.pack", "scenario_battle.bxon", sb, ws, work_dir=out / "staged")
    # church enter event, from a private events folder so the user's editor events are not touched
    events = out / "events"
    events.mkdir()
    (events / f"{CHURCH}.json").write_text(json.dumps({"events": [{
        "name": "battle probe", "trigger": {"kind": "enter"},
        "steps": [{"do": "fade_in", "frames": 10}, {"do": "battle", "scenario": SCENARIO}]}]}), encoding="utf-8")
    os.environ["LEVEL_EVENTS_DIR"] = str(events)
    import importlib
    import tools.level_events as LE
    LE = importlib.reload(LE)              # EVENTS is read at import time
    LE.build(CHURCH, ws, stage=True)
    R.export(ws, out / "export", "bin")
    return out / "export" / "luma"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("monster_row", type=int, help="enemy_base row (Metal slime knight = 10)")
    ap.add_argument("--name", default=None)
    ap.add_argument("--save", default="user_heliodor")
    ap.add_argument("--shots", type=int, default=6, help="screenshots, 3 s apart, once the battle is up")
    a = ap.parse_args()
    name = a.name or f"battle_m{a.monster_row}"
    mod = build(name, a.monster_row)
    out = OUT / name

    def hook(run, stage):
        if stage != f"act{a.shots - 1}":
            return
        chunks = [run.emu.read(addr, 0x10000) or bytes(0x10000) for addr in range(LINEAR[0], LINEAR[1], 0x10000)]
        (out / "ram_30000000.bin").write_bytes(b"".join(chunks))

    # the save's windows are cleared with B; the battle starts from the church's enter event by itself
    actions = [("B", 4, 6.0)] + [("B", 1, 3.0)] * (a.shots - 1)
    report = run_probe(name, mod, attempts=1, save=a.save, actions=actions, hook=hook)
    print(json.dumps({k: report.get(k) for k in ("ok", "crash", "screenshot", "action_shots")}, indent=1))
    return 0 if report.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
