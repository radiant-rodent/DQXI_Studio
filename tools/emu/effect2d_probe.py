#!/usr/bin/env python3
"""Emulator proof for the 2D light / effect and animated-tile authoring (Level Editor 2D view).

Boots the 2D-mode test save (``user_citra_2d``, Cobblestone church b011_105a) after the editor's Save-to-mod paths
changed it:
  * a copy of the church's light-ray effect (+0x178, tools/map2d.apply_level2d "duplicate") moved into the aisle,
    shown at every time of day, using a NEW sheet g0850<letter> made by tools/effect2d.py from a cyan recolour of
    the rays (a new 2d/model pack: renamed members, FNV-1 member hashes; new RomFS file through LayeredFS);
  * a NEW tile animation (tools/map2d.add_anims: AnimRGBA / AnimData grow) of two sheet tiles, 20 frames each,
    on a NEW chip painted on four overlay cells beside the carpet.

    python -m tools.emu.effect2d_probe [baseline]

Output: out/emu/probe/<name>/ (field.png, act*.png): the later shots must show cyan rays in the aisle and the
painted cells switching between the two tiles.
"""
from __future__ import annotations

import json
import shutil
import struct
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from tools import effect2d, map2d  # noqa: E402
from tools.emu import level_probe as LP  # noqa: E402

BG = "b011_105a"
LEVELS = ("b011_105a", "b011_105d")
RAYS_AT = (36, 31)                    # 8 px cells: the rays hang above this cell, in the aisle below the altar
CELLS = [(32, 29), (33, 29), (39, 29), (40, 29)]
FRAME_TILES = [(52, 0), (27, 1)]      # rgba sheet tiles (8 px) the new animation alternates between


def build(name: str, edit: bool) -> Path:
    from tests.emu import runner as R
    from tools.export_mod import stage_member

    out = LP.OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
    notes = {}
    if edit:
        # 1. the custom sheet (cyan rays) as a new pack
        reg = effect2d.registry()
        sheet = next((k for k, v in reg.items() if v["stem"] == "g0850"), None)
        if sheet is None:
            from PIL import Image

            im = Image.open(ROOT / "game_assets/textures/2d_sprites/g0850a.png").convert("RGBA")
            r, g, b, a = im.split()
            png = out / "cyan_rays.png"
            Image.merge("RGBA", (b, g, r, a)).save(png)
            sheet = effect2d.new_sheet("g0850", png)["sheet"]
        variant = ord(sheet[-1]) - ord("a")
        notes["sheet"] = sheet
        effect2d.stage(ws, only=[sheet])
        # 2. the effect record in each story state of the church
        members = []
        for level in LEVELS:
            raw = (map2d.DATA / "level2d" / level / "level2d.bxon").read_bytes()
            ray = next(o for o in map2d.objects(level) if o["kind"] == "effect" and o.get("sprite_type") == "g0850")
            rec_time = ray["time"]
            section = {"ops": [{"op": "duplicate", "offset": ray["record_offset"],
                                "set": {"0": 0xFF | variant << 8, "4": RAYS_AT[0], "6": RAYS_AT[1],
                                        "12": (rec_time & 0xFF) | 0x300}}]}
            patched, _n = map2d.apply_level2d(raw, section)
            members.append((f"level2d/{level}.pack", "level2d.bxon", patched))
        # 3. a new tile animation on a new chip, painted on overlay cells
        raw = (map2d.BG / BG / f"{BG}.chp").read_bytes()
        cm = map2d.ChipMap(raw)
        anims, _depth = map2d.chip_anims(raw)
        anim_id = len(anims) + 1
        new_chip = [FRAME_TILES[0][0], FRAME_TILES[0][1], 18, anim_id, 0x10]
        chip_id = len(cm.chips)
        start = dict((i, a) for i, (k, a) in enumerate(cm.layer_starts) if k == "overlay")
        top = max(start)                     # the last overlay layer
        tiles = [{"index": start[top] + (y - cm.ov_y) * cm.ov_cols + (x - cm.ov_x), "value": chip_id} for x, y in CELLS]
        chp = map2d.apply_chp(raw, tiles, [new_chip], [{"frames": [[c * 8, r * 8, 20] for c, r in FRAME_TILES]}])
        members.append((f"2d/bg/{BG}.pack", f"{BG}.chp", chp))
        notes.update(anim=anim_id, chip=chip_id, tiles=tiles)
        for n, (pack, member, data) in enumerate(members):
            edited = out / "edited" / f"{n}_{member}"
            edited.parent.mkdir(parents=True, exist_ok=True)
            edited.write_bytes(data)
            stage_member(pack, member, edited, ws, work_dir=out / "staged")
    R.export(ws, out / "export", "bin")
    (out / "notes.json").write_text(json.dumps(notes, indent=1), encoding="utf-8")
    print(json.dumps(notes))
    return out / "export" / "luma"


def main() -> int:
    mode = sys.argv[1] if len(sys.argv) > 1 else "edit"
    name = f"fx2d_{mode}_{int(time.time()) % 100000}"
    mod = build(name, mode != "baseline")
    # close the welcome windows, then a few shots 0.2-0.4 s apart (the animation switches every 1/3 s)
    actions = [("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 1.5)] + [("UP", 1, 0.25 + 0.1 * (k % 2)) for k in range(6)]
    report = LP.run_probe(name, mod, attempts=2, save="user_citra_2d", actions=actions)
    print(json.dumps({k: report.get(k) for k in ("name", "action_shots", "crash", "ok")}, indent=1))
    return 0 if report.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
