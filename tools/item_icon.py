#!/usr/bin/env python3
"""Import a PNG as an item icon (docs/EDITOR_GAPS_PLAN.md 5.2).

Item icons are loose ``ui/item/<icon>.bch`` files holding one 64x64 texture. LayeredFS cannot add files, so a new icon
goes over an icon file no item row names (the editor offers those). The PNG is scaled to 64x64 (nearest neighbour for
pixel art up to 64 px, smooth for larger pictures), written with BchBuild ``retex`` (RGBA8) into
``<mod>/romfs/ui/item/<icon>.bch``, and the editor's preview ``game_assets/textures/ui/item/<icon>.png`` is replaced
(the extracted one is kept once as ``<icon>.retail.png``). The item row's ``icon`` string is set in the Items panel.

    python -m tools.item_icon import picture.png Daiji_0010 [--smooth] [--mod mod]
    python -m tools.item_icon reset Daiji_0010 [--mod mod]
"""
from __future__ import annotations

import argparse
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BCHBUILD = ROOT / "tools" / "bch_build" / "bin" / "Release" / "net9.0" / "BchBuild.exe"
RETAIL = ROOT / "game_data" / "romfs" / "ui" / "item"
PREVIEW = ROOT / "game_assets" / "textures" / "ui" / "item"


def import_icon(png: Path, icon: str, mod: Path, smooth: bool | None = None) -> Path:
    from PIL import Image

    src = RETAIL / f"{icon}.bch"
    if not src.is_file():
        raise SystemExit(f"no icon file {src.relative_to(ROOT)}: pick an existing icon to take over")
    img = Image.open(png).convert("RGBA")
    if smooth is None:
        smooth = max(img.size) > 64
    img = img.resize((64, 64), Image.LANCZOS if smooth else Image.NEAREST)
    work = ROOT / "build" / "item_icons"
    work.mkdir(parents=True, exist_ok=True)
    scaled = work / f"{icon}.png"
    img.save(scaled)
    out = mod / "romfs" / "ui" / "item" / f"{icon}.bch"
    out.parent.mkdir(parents=True, exist_ok=True)
    r = subprocess.run([str(BCHBUILD), "retex", str(src), str(scaled), str(out), "RGBA8"], capture_output=True, text=True)
    if r.returncode:
        raise SystemExit("BchBuild retex failed:\n" + r.stdout[-1500:] + r.stderr[-1500:])
    PREVIEW.mkdir(parents=True, exist_ok=True)
    keep = PREVIEW / f"{icon}.retail.png"
    if (PREVIEW / f"{icon}.png").is_file() and not keep.is_file():
        shutil.copyfile(PREVIEW / f"{icon}.png", keep)
    shutil.copyfile(scaled, PREVIEW / f"{icon}.png")
    return out


def reset_icon(icon: str, mod: Path) -> None:
    (mod / "romfs" / "ui" / "item" / f"{icon}.bch").unlink(missing_ok=True)
    keep = PREVIEW / f"{icon}.retail.png"
    if keep.is_file():
        shutil.copyfile(keep, PREVIEW / f"{icon}.png")
        keep.unlink()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    i = sub.add_parser("import")
    i.add_argument("png", type=Path)
    i.add_argument("icon", help="icon file stem to take over (ui/item/<icon>.bch)")
    g = i.add_mutually_exclusive_group()
    g.add_argument("--smooth", action="store_true", help="smooth scaling (default only for pictures larger than 64 px)")
    g.add_argument("--pixel", action="store_true", help="nearest-neighbour scaling")
    i.add_argument("--mod", type=Path, default=ROOT / "mod")
    r = sub.add_parser("reset")
    r.add_argument("icon")
    r.add_argument("--mod", type=Path, default=ROOT / "mod")
    a = ap.parse_args()
    if a.cmd == "import":
        out = import_icon(a.png, a.icon, a.mod, True if a.smooth else False if a.pixel else None)
        print(f"icon {a.icon} -> {out}")
    else:
        reset_icon(a.icon, a.mod)
        print(f"icon {a.icon} back to retail")
    return 0


if __name__ == "__main__":
    sys.exit(main())
