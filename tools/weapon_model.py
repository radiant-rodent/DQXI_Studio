#!/usr/bin/env python3
"""Weapon models from a sprite (docs/EDITOR_GAPS_PLAN.md 5.3).

An item row shows the weapon model ``<res_model3d code><variant letter>`` (``field_model`` in the field, ``battle_model``
in battle; ``model_variant`` 0..3 = a..d). LayeredFS cannot add files, so a new weapon goes over model files no item row
names. ``free`` lists them; ``sprite`` extrudes a PNG sprite into a solid model (front and back quads plus 1-pixel side
walls, ``tools/sprite_mesh.py``) and writes both models into ``<mod>/romfs/3d/model``.

The sprite is drawn pommel bottom-left to tip top-right; ``--grip`` is the pixel the hand holds and
``--px`` the size of one pixel in game units (0.06: a 16 px sword is about 1.3 units, like retail swords).

    python -m tools.weapon_model free [--table build/table_edits/syscmn/item.bxon]
    python -m tools.weapon_model sprite sword.png --battle 1098:0 --field 1267:0 [--grip 3,3] [--px 0.06] [--mod mod]
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from tools.table_edit import Table  # noqa: E402

PACKS = ROOT / "game_data" / "packs"
ROMFS = ROOT / "game_data" / "romfs"
EDITED = ROOT / "build" / "table_edits" / "syscmn" / "item.bxon"
BCHBUILD = ROOT / "tools" / "bch_build" / "bin" / "Release" / "net9.0" / "BchBuild.exe"
LETTERS = "abcd"


def codes() -> list[str]:
    t = Table("gamecmn/res_model3d.json", (PACKS / "gamecmn" / "res_model3d.bxon").read_bytes())
    f = t.field("code")
    return [str(t.value(r, f)) for r in range(len(t))]


def used(table: Path) -> set[tuple[int, int]]:
    it = Table("syscmn/item.json", table.read_bytes())
    fm, bm, mv = it.field("field_model"), it.field("battle_model"), it.field("model_variant")
    out = set()
    for r in range(len(it)):
        for f in (fm, bm):
            v = int(it.value(r, f))
            if v != 65535:
                out.add((v, int(it.value(r, mv))))
    return out


def free(table: Path) -> dict:
    """Weapon model files (w0xxx battle: bare weapon in hand; w1xxx field: carried, swords sheathed) whose (res_model3d row, variant) no item row names."""
    taken = used(table)
    mod_models = ROOT / "mod" / "romfs" / "3d" / "model"
    out = {"field": [], "battle": []}
    for row, code in enumerate(codes()):
        if not code.startswith(("w0", "w1")):
            continue
        for k, letter in enumerate(LETTERS):
            name = f"{code}{letter}"
            if (row, k) in taken or not (ROMFS / "3d" / "model" / f"{name}.pack").is_file():
                continue
            out["battle" if code.startswith("w0") else "field"].append(
                {"row": row, "variant": k, "model": name, "in_mod": (mod_models / f"{name}.pack").is_file()})
    return out


def build(png: Path, row: int, variant: int, mod: Path, grip, px: float, work: Path) -> Path:
    from tools import sprite_mesh
    from tools.patch_asset import rebuild_pack

    name = f"{codes()[row]}{LETTERS[variant]}"
    donor = PACKS / "3d" / "model" / name / f"{name}.bch"
    if not donor.is_file():
        raise SystemExit(f"no model {name} (extract it first)")
    info = subprocess.run([str(BCHBUILD), "info", str(donor)], capture_output=True, text=True).stdout
    # the texture keeps the donor's name (w1307a's is w0107a; emulator-proven with a sprite sword)
    tex = next((ln.split()[1] for ln in info.splitlines() if ln.strip().startswith("tex ")), name)
    spec = sprite_mesh.weapon_spec(donor, png, tex, f"{name}_import_MT", grip, px)
    spec["materials"][0]["template"] = next(ln.split()[1] for ln in info.splitlines() if ln.strip().startswith("mat "))
    work.mkdir(parents=True, exist_ok=True)
    sp = work / f"{name}_spec.json"
    sp.write_text(json.dumps(spec), encoding="utf-8")
    bch = work / f"{name}.bch"
    r = subprocess.run([str(BCHBUILD), "build", str(sp), str(bch)], capture_output=True, text=True)
    if r.returncode:
        raise SystemExit(r.stdout[-2000:] + r.stderr[-2000:])
    tgt = mod / "romfs" / "3d" / "model" / f"{name}.pack"
    tgt.parent.mkdir(parents=True, exist_ok=True)
    rebuild_pack(ROMFS / "3d" / "model" / f"{name}.pack", f"{name}.bch", bch, tgt)
    # editor preview: the model viewer reads game_data/packs; keep the import next to it
    prev = ROOT / "build" / "weapon_models" / f"{name}.bch"
    prev.parent.mkdir(parents=True, exist_ok=True)
    prev.write_bytes(bch.read_bytes())
    return tgt


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("free")
    f.add_argument("--table", type=Path)
    s = sub.add_parser("sprite")
    s.add_argument("png", type=Path)
    s.add_argument("--field", required=True, help="ROW:VARIANT of the field model to take over")
    s.add_argument("--battle", required=True, help="ROW:VARIANT of the battle model to take over")
    s.add_argument("--grip", default="3,3", help="pixel the hand holds (x,y from the bottom left)")
    s.add_argument("--px", type=float, default=0.06)
    s.add_argument("--mod", type=Path, default=ROOT / "mod")
    a = ap.parse_args()
    if a.cmd == "free":
        print(json.dumps(free(a.table or (EDITED if EDITED.is_file() else PACKS / "syscmn" / "item.bxon"))))
        return 0
    grip = tuple(float(v) for v in a.grip.split(","))
    work = ROOT / "build" / "weapon_models"
    for spec in (a.field, a.battle):
        row, var = (int(v) for v in spec.split(":"))
        print(f"wrote {build(a.png, row, var, a.mod, grip, a.px, work)}")
    print(json.dumps({"field_model": int(a.field.split(":")[0]), "battle_model": int(a.battle.split(":")[0]),
                      "model_variant": int(a.field.split(":")[1])}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
