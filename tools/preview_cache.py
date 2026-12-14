#!/usr/bin/env python3
"""Preview pictures for the Level card's gallery, made on demand from the game files on this PC (mod/ first, so
custom maps and replaced pictures show as they are in the mod). Nothing here is shipped pre-made.

    python -m tools.preview_cache list [--mod mod]          what the gallery can show (JSON): 3D battle places,
                                                             2D backdrops, 3D / 2D bottom-screen maps
    python -m tools.preview_cache make [--mod mod] [--only bg2d|map3d|map2d] [--force]
                                                             decode the missing / outdated pictures into
                                                             build/previews/{bg2d,map3d,map2d}/ (one JSON line per file)
    python -m tools.preview_cache music <BGM_T03> [--mod mod]   decode one music track (sound/str/<name>.dspadpcm.bcstm)
                                                             with tools/audio_tool into build/previews/music/<name>.wav

* 2D backdrops: ``2d/battle2/background/<stem>_<time><letter>.bch`` decoded with tools/model_tool.BchParser (daytime
  first), the picture cut out of its padded texture.
* Maps: the picture texture of ``ui/map/<level>_{3d,2d}.pack`` (tools/level_map_image.get, which reads mod/ first),
  scaled to 256 px.
* 3D battle places are not made here: DQXI Studio renders them itself (its own OpenGL renderer, offscreen) from the
  level's converted model, into build/previews/bg3d/.

A picture is remade when its source file is newer than it.
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

OUT = ROOT / "build" / "previews"
ROMFS = ROOT / "game_data" / "romfs"


def _src(mod: Path, rel: str) -> Path | None:
    """The file as the game would load it: mod/romfs first, then the retail romfs."""
    for base in (mod / "romfs", ROMFS):
        p = base / rel
        if p.is_file():
            return p
    return None


def _fresh(dst: Path, src: Path) -> bool:
    return dst.is_file() and dst.stat().st_mtime >= src.stat().st_mtime


def _bg2d_source(mod: Path, name: str) -> Path | None:
    stem, _, letter = name.rpartition("_")
    for t in "2143":                                   # daytime first
        p = _src(mod, f"2d/battle2/background/{stem}_{t}{letter}.bch")
        if p:
            return p
    return None


def _map_levels(mod: Path, mode: str) -> list[str]:
    names = set()
    for base in (ROMFS, mod / "romfs"):
        d = base / "ui" / "map"
        if d.is_dir():
            names.update(p.name[: -len(f"_{mode}.pack")] for p in d.glob(f"*_{mode}.pack"))
    return sorted(n for n in names if not n.startswith("world_map"))


def listing(mod: Path) -> dict:
    from tools import level_music as LM

    bg3d = []
    for s in LM.stages(mod):
        lv = s.get("level")
        if lv:
            bg3d.append({"id": s["id"], "level": lv, "place": s.get("place"), "bg2d": s.get("bg2d")})
    bg2d = []
    for b in LM.bg2d_list(mod):
        if b["id"] and _bg2d_source(mod, b["name"]):
            bg2d.append({"id": b["id"], "name": b["name"], "place": b["place"]})
    return {"out": str(OUT), "bg3d": bg3d, "bg2d": bg2d, "map3d": _map_levels(mod, "3d"), "map2d": _map_levels(mod, "2d")}


def make_bg2d(mod: Path, name: str, force: bool) -> str | None:
    from PIL import Image, ImageChops

    from tools.model_tool import BchParser

    src = _bg2d_source(mod, name)
    if src is None:
        return None
    dst = OUT / "bg2d" / f"{name}.png"
    if not force and _fresh(dst, src):
        return str(dst)
    tex = dict(BchParser(src.read_bytes(), source_path=src).extract_textures())
    if not tex:
        return None
    im = max(tex.values(), key=lambda t: t.width * t.height).convert("RGBA")
    # the picture sits in the top-left of a padded texture: cut away everything of the padding colour
    pad = Image.new("RGBA", im.size, im.getpixel((im.width - 1, im.height - 1)))
    box = ImageChops.difference(im, pad).convert("L").point(lambda v: 255 if v > 8 else 0).getbbox()
    if box and box[2] - box[0] > 8 and box[3] - box[1] > 8:
        im = im.crop((box[0] + 2, box[1] + 2, box[2] - 2, box[3] - 2))   # minus the white frame
    dst.parent.mkdir(parents=True, exist_ok=True)
    im.save(dst)
    return str(dst)


def make_map(mod: Path, level: str, mode: str, force: bool) -> str | None:
    from PIL import Image

    from tools import level_map_image as M

    src = _src(mod, f"ui/map/{level}_{mode}.pack")
    if src is None:
        return None
    dst = OUT / f"map{mode}" / f"{level}.png"
    if not force and _fresh(dst, src):
        return str(dst)
    dst.parent.mkdir(parents=True, exist_ok=True)
    try:
        M.get(level, mod, dst, mode=mode)
    except (SystemExit, Exception):  # noqa: BLE001 - layouts without a level picture ("nomap")
        return None
    im = Image.open(dst)
    im.thumbnail((256, 256))
    im.save(dst)
    return str(dst)


def make_music(mod: Path, stem: str, force: bool) -> str | None:
    from tools.audio_tool import bcstm_to_wav

    src = _src(mod, f"sound/str/{stem}.dspadpcm.bcstm")
    if src is None:
        return None
    dst = OUT / "music" / f"{stem}.wav"
    if force or not _fresh(dst, src):
        dst.parent.mkdir(parents=True, exist_ok=True)
        tmp = dst.with_suffix(".part")
        bcstm_to_wav(src.read_bytes(), tmp)
        tmp.replace(dst)
    return str(dst)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("cmd", choices=["list", "make", "music"])
    ap.add_argument("name", nargs="?")
    ap.add_argument("--mod", type=Path, default=ROOT / "mod")
    ap.add_argument("--only", choices=["bg2d", "map3d", "map2d"])
    ap.add_argument("--force", action="store_true")
    ap.add_argument("--out", type=Path, help="previews folder (default build/previews); DQXI Studio passes its own, which "
                                            "differs from this checkout's when it runs on a project overlay (DQXI_PROJECT_ROOT)")
    a = ap.parse_args()
    if a.out:
        global OUT
        OUT = a.out
    if a.cmd == "music":
        wav = make_music(a.mod, a.name or "", a.force)
        print(json.dumps({"name": a.name, "wav": wav}))
        return 0 if wav else 1
    lst = listing(a.mod)
    if a.cmd == "list":
        print(json.dumps(lst, ensure_ascii=False))
        return 0
    done = 0
    if a.only in (None, "bg2d"):
        for b in lst["bg2d"]:
            if make_bg2d(a.mod, b["name"], a.force):
                done += 1
                print(json.dumps({"kind": "bg2d", "key": str(b["id"])}), flush=True)
    for mode in ("3d", "2d"):
        if a.only in (None, f"map{mode}"):
            for lv in lst[f"map{mode}"]:
                if make_map(a.mod, lv, mode, a.force):
                    done += 1
                    print(json.dumps({"kind": f"map{mode}", "key": lv}), flush=True)
    print(json.dumps({"done": done}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
