#!/usr/bin/env python3
"""Emulator proof for NEW map ids (tools/table_extend.py), save ``user_heliodor``.

    python -m tools.emu.new_id_probe [--no-code]   # --no-code: same data without the code patch (control)

Builds a test mod in which
* every per-map table has a 1,455th row (map id 1454, name ``x001_001a``, row copied from the house ``b002_105a``);
* ``level3d/x001_001a.pack``, ``level2d/x001_001a.pack`` and ``3d/bg/x001_001a.pack`` are NEW RomFS files (the house,
  with its background model stretched 1.8x in x so it cannot be mistaken for the retail house);
* the church door (``b002_101a`` exit, locator 6) leads to map id 1454;
* code.bin has the map count raised to 1455 at the 27 sites.
Then walks out of the church door. Screenshots + report in out/emu/probe/new_id_*.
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

from tools.emu import level_probe as P  # noqa: E402
from tools.emu import stage_probe as MC  # noqa: E402

NAME, DONOR = "x001_001a", "b002_105a"


def church_exit_to(map_id: int) -> bytes:
    import tools.level_records as lr

    raw = bytearray((P.LEVELS / "b002_101a" / "level3d.bxon").read_bytes())
    lv = lr.Level(bytes(raw))
    n = 0
    for arr in lv.arrays.values():
        if arr.esize == 24 and arr.parent is not None and arr.parent.esize == 1092:
            if arr.desc - (arr.parent.block + arr.parent_index * arr.parent.esize) == 0x68:
                for i in range(arr.count):
                    b = arr.block + i * 24 + 0x0C
                    w = struct.unpack_from("<I", raw, b)[0]
                    struct.pack_into("<I", raw, b, (w & 0xFFFF0000) | map_id)
                    n += 1
    if not n:
        raise SystemExit("church has no exit record")
    return bytes(raw)


def stretched_bch(pack_path: Path, member: str) -> bytes:
    from tools import pack as packlib
    from tools.model_patch import BchParser, apply_positions

    bch = next(e.data for e in packlib.Pack.parse(pack_path.read_bytes()).entries if e.name == member)
    models = BchParser(bch).parse_models("p", dedupe=False)
    seen, pos = set(), []
    for m in (m for model in models for m in model.meshes if m.positions and m.indices):
        key = (tuple(round(c, 4) for p in m.positions for c in p), tuple(m.indices))
        if key not in seen:
            seen.add(key)
            pos += [(x * 1.8, y, z) for x, y, z in m.positions]
    return apply_positions(bch, pos)[0]


def main() -> int:
    from tests.emu import runner as R
    from tools.export_mod import stage_member
    from tools.patch_asset import rebuild_pack
    from tools.table_extend import add_map

    with_code = "--no-code" not in sys.argv
    name = ("new_id" if with_code else "new_id_nocode") + f"_{int(time.time()) % 100000}"
    out = P.OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
    rep = add_map(DONOR, NAME, ws, ws / "code" / "code.bin" if with_code else None, work=out / "work")
    bg = ws / "romfs" / "3d" / "bg" / f"{NAME}.pack"
    f = out / "work" / f"{NAME}.bch"
    f.write_bytes(stretched_bch(bg, f"{NAME}.bch"))
    rebuild_pack(bg, f"{NAME}.bch", f, bg)
    f = out / "work" / "church_level3d.bxon"
    f.write_bytes(church_exit_to(rep["map_id"]))
    stage_member("level3d/b002_101a.pack", "level3d.bxon", f, ws, work_dir=out / "staged")

    # new RomFS paths: the exporter writes them with --allow-new-files (tests/emu/runner.export passes it; Azahar adds them)
    R.export(ws, out / "export", "bin")
    luma = out / "export" / "luma"
    title = luma / "titles" / "0004000000199200"
    rep["exported_new_files"] = sorted(str(p.relative_to(title)) for p in title.rglob(f"*{NAME}*"))
    (out / "build.json").write_text(json.dumps(rep, indent=1), encoding="utf-8")

    actions = [("WALK:D", 1.5, 1.0)] * 4 + [("WAIT", 0, 6.0), ("B", 3, 1.0), ("WAIT", 0, 2.0)]
    run = MC.fast_run(name, luma, actions)
    print(json.dumps({k: run.get(k) for k in ("name", "t", "crash", "error", "action_shots")}, indent=1))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
