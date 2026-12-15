#!/usr/bin/env python3
"""Generate a level's collision from a model (docs/agents/EDITOR_GAPS_PLAN.md 2.3, docs/reference/COLLISION.md).

The layout that works in the emulator (a custom dungeon level):

* ``<bg>_chit.rcb`` (hero) = walls + walkable floor;
* ``<bg>_yhit.rcb`` (roaming monster symbols) = walls only.

From the model:

* floor = faces whose normal points up (ny > 0.7) at or below ``--floor-max`` (so rock tops / roofs above the walkable
  level are left out: monsters spawned standing on them);
* walls = steep faces. Each one becomes a vertical quad over its widest XZ edge, from its lowest point up ``--wall-height``
  (low ledges still stop the hero), duplicates merged, and written with both windings: a collision triangle only blocks
  from the side its normal faces (emulator-proven), so a model wall wound the wrong way would let the hero out.

The result is written to ``game_assets/maps/<bg>/<bg>_{chit,yhit}.generated.rcb``. The Level Editor and Save to mod
(``asset_replace.replace_map``) start from these files instead of the retail ones while they exist, so later edits stack.
With ``--stage <mod>`` both are also put into ``<mod>/romfs/3d/bg/<bg>.pack``.

    python -m tools.collision_gen <level> --obj model.obj [--wall-height 3] [--floor-max 0.5] [--stage <mod>]
    python -m tools.collision_gen <level> --reset          # delete the generated files (back to the retail collision)
"""
from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))


def generated_path(bg: str, kind: str) -> Path:
    return ROOT / "game_assets" / "maps" / bg / f"{bg}_{kind}.generated.rcb"


def base_rcb(bg: str, kind: str) -> bytes:
    """The collision file edits start from: the generated one when present, else retail."""
    g = generated_path(bg, kind)
    if g.is_file():
        return g.read_bytes()
    return (ROOT / "game_data" / "packs" / "3d" / "bg" / bg / f"{bg}_{kind}.rcb").read_bytes()


def _normal(a, b, c):
    u = (b[0] - a[0], b[1] - a[1], b[2] - a[2])
    v = (c[0] - a[0], c[1] - a[1], c[2] - a[2])
    return (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])


def split_model(verts, faces, wall_height: float, floor_max: float | None, floor_min: float | None = None):
    """Returns (floor faces as vertex triples, wall quads as 4 points)."""
    floors, walls = [], {}
    for f in faces:
        a, b, c = (verts[i] for i in f)
        n = _normal(a, b, c)
        ln = math.sqrt(n[0] ** 2 + n[1] ** 2 + n[2] ** 2)
        if ln < 1e-9:
            continue
        ny = n[1] / ln
        if ny > 0.7:
            ys = (a[1], b[1], c[1])
            if floor_max is not None and max(ys) > floor_max + 1e-4:
                continue
            if floor_min is not None and min(ys) < floor_min - 1e-4:
                continue
            floors.append((a, b, c))
        elif abs(ny) <= 0.7:
            pts = (a, b, c)
            # widest XZ edge = the wall's footprint
            best = max(((p, q) for i, p in enumerate(pts) for q in pts[i + 1:]),
                       key=lambda pq: (pq[0][0] - pq[1][0]) ** 2 + (pq[0][2] - pq[1][2]) ** 2)
            (x0, _, z0), (x1, _, z1) = best
            if (x0 - x1) ** 2 + (z0 - z1) ** 2 < 1e-6:
                continue
            y0 = min(p[1] for p in pts)
            # same footprint and base band -> one wall (stacked rows of a tiled wall collapse into one quad)
            seg = tuple(sorted([(round(x0, 3), round(z0, 3)), (round(x1, 3), round(z1, 3))]))
            key = (seg, round(y0 / max(wall_height, 0.1)))
            if key not in walls or y0 < walls[key][0]:
                walls[key] = (y0, (x0, z0), (x1, z1))
    quads = []
    for y0, (x0, z0), (x1, z1) in walls.values():
        quads.append([(x0, y0, z0), (x0, y0 + wall_height, z0), (x1, y0 + wall_height, z1), (x1, y0, z1)])
    return floors, quads


def to_obj(floors, quads, with_floor: bool) -> str:
    vs, fs = [], []
    for q in quads:
        base = len(vs) + 1
        vs += q
        fs.append(f"f {base} {base + 1} {base + 2} {base + 3}")
        fs.append(f"f {base + 3} {base + 2} {base + 1} {base}")       # both windings: one-sided triangles
    if with_floor:
        for t in floors:
            base = len(vs) + 1
            vs += t
            fs.append(f"f {base} {base + 1} {base + 2}")
    return "\n".join([f"v {p[0]:.4f} {p[1]:.4f} {p[2]:.4f}" for p in vs] + fs) + "\n"


def generate(level: str, obj: Path, wall_height: float = 3.0, floor_max: float | None = None,
             floor_min: float | None = None, stage: Path | None = None, grid: float | None = None) -> dict:
    from tools import rcb_tool
    from tools.model_import import read_obj

    bg = rcb_tool.bg_name(level)
    verts, _uv, _n, tris = read_obj(Path(obj))
    faces = [tuple(c[0] for c in t) for t in tris]
    floors, quads = split_model(verts, faces, wall_height, floor_max, floor_min)
    if not floors:
        raise SystemExit("the model has no up-facing faces in the floor range: nothing to walk on")
    work = ROOT / "build" / "collision_gen" / bg
    work.mkdir(parents=True, exist_ok=True)
    both, walls = work / "walls_floor.obj", work / "walls.obj"
    both.write_text(to_obj(floors, quads, True))
    walls.write_text(to_obj(floors, quads, False))
    retail = ROOT / "game_data" / "packs" / "3d" / "bg" / bg
    out = {"level": level, "bg": bg, "floor_triangles": len(floors), "walls": len(quads), "files": {}}
    for kind, src in (("chit", both), ("yhit", walls)):
        donor = (retail / f"{bg}_{kind}.rcb").read_bytes()
        if kind == "yhit" and not quads:
            data = rcb_tool.from_obj(donor, both, grid=grid)        # no walls at all: keep monsters on the floor mesh
        else:
            data = rcb_tool.from_obj(donor, src, grid=grid)
        g = generated_path(bg, kind)
        g.parent.mkdir(parents=True, exist_ok=True)
        g.write_bytes(data)
        out["files"][kind] = str(g.relative_to(ROOT))
        if stage is not None:
            from tools.export_mod import stage_member

            stage_member(f"3d/bg/{bg}.pack", f"{bg}_{kind}.rcb", g, Path(stage), work_dir=work / "staged")
    if stage is not None:
        out["staged"] = str(Path(stage) / "romfs" / "3d" / "bg" / f"{bg}.pack")
    return out


def reset(level: str) -> dict:
    from tools import rcb_tool

    bg = rcb_tool.bg_name(level)
    gone = []
    for kind in ("chit", "yhit"):
        g = generated_path(bg, kind)
        if g.is_file():
            g.unlink()
            gone.append(str(g.relative_to(ROOT)))
    return {"level": level, "bg": bg, "removed": gone}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("level")
    ap.add_argument("--obj", type=Path)
    ap.add_argument("--wall-height", type=float, default=3.0)
    ap.add_argument("--floor-max", type=float, default=None, help="leave out up-facing faces above this height")
    ap.add_argument("--floor-min", type=float, default=None)
    ap.add_argument("--grid", type=float, default=None, help="split into one shape per grid x grid cell")
    ap.add_argument("--stage", type=Path, default=None, help="mod folder to stage into")
    ap.add_argument("--reset", action="store_true")
    a = ap.parse_args()
    if a.reset:
        print(json.dumps(reset(a.level)))
        return 0
    if a.obj is None:
        ap.error("--obj is required")
    print(json.dumps(generate(a.level, a.obj, a.wall_height, a.floor_max, a.floor_min, a.stage, a.grid)))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
