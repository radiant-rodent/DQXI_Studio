#!/usr/bin/env python3
"""Build a level background model (.bch) from an OBJ (docs/EDITOR_GAPS_PLAN.md 2.2).

Input: an OBJ with its MTL (``map_Kd`` textures, or ``Kd`` colours) and optional vertex colours (``v x y z r g b``, 0..1;
the background combiner multiplies them in: fragment light x vertex colour x texture x 2, so 0.5 = unlit). ``--scale``
converts to game units (1.7 = adult height).

Output: ``<out>.bch`` built with BchBuild (tools/bch_build, SPICA) on the Heliodor church background, the donor the game
accepts (the sewer one re-saved by SPICA hangs the game), one mesh per material (split below 60k vertices), textures as
RGBA8 at power-of-two sizes. Also ``<out>.scaled.obj`` (game units) for tools/collision_gen.py.

Warns about faces facing down or more than ``--ceiling`` above the lowest floor: the dungeon camera looks down from high
above, and a roof hides the hero (leave dungeon rooms without a ceiling).

    python -m tools.level_model model.obj build/level_model/my_room [--scale 1.7] [--ceiling 4]
Then: Level Editor > Clone level into slot with the .bch, and Collision from model with the .scaled.obj.
"""
from __future__ import annotations

import argparse
import json
import math
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

BCHBUILD = ROOT / "tools" / "bch_build" / "bin" / "Release" / "net9.0" / "BchBuild.exe"
DONOR_BCH = ROOT / "game_data" / "packs" / "3d" / "bg" / "b002_101a" / "b002_101a.bch"
TEMPLATE_MAT, TEMPLATE_MESH, TEMPLATE_NODE = "ya_b002_floor_01", 17, 28      # emulator-proven (custom dungeon level)


def read_mtl(path: Path) -> dict:
    mats, cur = {}, None
    if not path.is_file():
        return mats
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        parts = line.strip().split(maxsplit=1)
        if not parts:
            continue
        key, rest = parts[0], (parts[1] if len(parts) > 1 else "")
        if key == "newmtl":
            cur = mats.setdefault(rest.strip(), {})
        elif cur is not None and key == "map_Kd":
            cur["map"] = rest.strip().split()[-1]
        elif cur is not None and key == "Kd":
            cur["kd"] = [float(v) for v in rest.split()[:3]]
        elif cur is not None and key in ("d", "Tr"):
            cur["alpha"] = float(rest.split()[0]) if key == "d" else 1.0 - float(rest.split()[0])
    return mats


def read_obj(path: Path):
    """Positions, colours, uvs, normals, faces ((v, vt, vn) corners, material) and the MTL file name."""
    vs, cols, vts, vns, faces = [], [], [], [], []
    mat, mtllib = "default", None
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        p = line.split()
        if not p:
            continue
        if p[0] == "v":
            vs.append(tuple(float(x) for x in p[1:4]))
            cols.append(tuple(float(x) for x in p[4:7]) if len(p) >= 7 else None)
        elif p[0] == "vt":
            vts.append((float(p[1]), float(p[2]) if len(p) > 2 else 0.0))
        elif p[0] == "vn":
            vns.append(tuple(float(x) for x in p[1:4]))
        elif p[0] == "usemtl":
            mat = p[1] if len(p) > 1 else "default"
        elif p[0] == "mtllib":
            mtllib = " ".join(p[1:])
        elif p[0] == "f":
            corners = []
            for tok in p[1:]:
                a = tok.split("/")

                def ix(t, n):
                    if not t:
                        return -1
                    i = int(t)
                    return i - 1 if i > 0 else n + i
                corners.append((ix(a[0], len(vs)), ix(a[1] if len(a) > 1 else "", len(vts)), ix(a[2] if len(a) > 2 else "", len(vns))))
            for k in range(1, len(corners) - 1):
                faces.append(((corners[0], corners[k], corners[k + 1]), mat))
    return vs, cols, vts, vns, faces, mtllib


def _pow2(n: int, cap: int = 512) -> int:
    p = 8
    while p < n and p < cap:
        p *= 2
    return p


def texture_png(mat: dict, base: Path, out: Path) -> None:
    from PIL import Image

    src = base / mat["map"] if mat.get("map") else None
    if src is not None and src.is_file():
        img = Image.open(src).convert("RGBA")
    else:
        kd = mat.get("kd", [0.8, 0.8, 0.8])
        img = Image.new("RGBA", (8, 8), tuple(int(max(0.0, min(1.0, c)) * 255) for c in kd) + (255,))
    w, h = _pow2(img.width), _pow2(img.height)
    if (w, h) != img.size:
        # pixel art stays crisp; anything big is smoothed
        img = img.resize((w, h), Image.NEAREST if max(img.size) <= 64 else Image.LANCZOS)
    img.save(out)


def build(obj: Path, out: Path, scale: float = 1.0, ceiling: float = 4.0) -> dict:
    vs, cols, vts, vns, faces, mtllib = read_obj(obj)
    if not faces:
        raise SystemExit("the OBJ has no faces")
    mats = read_mtl(obj.parent / mtllib) if mtllib else {}
    out.parent.mkdir(parents=True, exist_ok=True)
    work = out.parent / (out.name + "_work")
    work.mkdir(parents=True, exist_ok=True)
    P = [(x * scale, y * scale, z * scale) for x, y, z in vs]
    # lowest up-facing face = the floor the "no ceiling" check measures from
    def normal(t):
        a, b, c = (P[i[0]] for i in t)
        u = (b[0] - a[0], b[1] - a[1], b[2] - a[2])
        v = (c[0] - a[0], c[1] - a[1], c[2] - a[2])
        n = (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])
        ln = math.sqrt(sum(x * x for x in n)) or 1.0
        return (n[0] / ln, n[1] / ln, n[2] / ln)
    floor_ys = [min(P[i[0]][1] for i in t) for t, _ in faces if normal(t)[1] > 0.7]
    floor = min(floor_ys) if floor_ys else min(p[1] for p in P)
    ceilings = sum(1 for t, _ in faces if normal(t)[1] < -0.7)
    high = sum(1 for t, _ in faces if min(P[i[0]][1] for i in t) > floor + ceiling)
    groups: dict[str, dict] = {}
    for t, mat in faces:
        g = groups.setdefault(mat, {"verts": [], "tris": []})
        n = normal(t)
        for v, vt, vn in t:
            uv = vts[vt] if 0 <= vt < len(vts) else (0.0, 0.0)
            nn = vns[vn] if 0 <= vn < len(vns) else n
            c = cols[v] if cols[v] is not None else (0.5, 0.5, 0.5)
            p = P[v]
            g["tris"].append(len(g["verts"]))
            g["verts"].append([round(p[0], 4), round(p[1], 4), round(p[2], 4), round(uv[0], 5), round(1.0 - uv[1], 5),
                               nn[0], nn[1], nn[2], c[0], c[1], c[2], 1.0])
    spec = {"donor": str(DONOR_BCH), "clear_other_models": True, "textures": [], "materials": [], "meshes": []}
    for k, (mat, g) in enumerate(sorted(groups.items())):
        name = f"lm_{k:02d}"
        png = work / f"{name}.png"
        texture_png(mats.get(mat, {}), obj.parent, png)
        cut = mats.get(mat, {}).get("alpha", 1.0) < 1.0
        spec["textures"].append({"name": name, "png": str(png), "format": "RGBA8"})
        spec["materials"].append({"name": name, "template": TEMPLATE_MAT, "tex0": name, "nearest": True, "wrap": "repeat",
                                  **({"alpha_test": 128, "cull": "none"} if cut else {})})
        tris = g["tris"]
        for start in range(0, len(tris), 60000 - 60000 % 3):
            chunk = tris[start:start + 60000 - 60000 % 3]
            used = sorted(set(chunk))
            remap = {o: i for i, o in enumerate(used)}
            spec["meshes"].append({"material": name, "template_mesh": TEMPLATE_MESH, "node": TEMPLATE_NODE, "layer": 1 if cut else 0,
                                   "verts": [g["verts"][i] for i in used], "tris": [remap[i] for i in chunk]})
    sp = work / "bg_spec.json"
    sp.write_text(json.dumps(spec), encoding="utf-8")
    bch = out.with_suffix(".bch")
    if not BCHBUILD.is_file():
        raise SystemExit(f"BchBuild is not built: dotnet build {ROOT / 'tools' / 'bch_build'} -c Release")
    r = subprocess.run([str(BCHBUILD), "build", str(sp), str(bch)], capture_output=True, text=True)
    if r.returncode != 0 or not bch.is_file():
        raise SystemExit(f"BchBuild failed: {(r.stderr or r.stdout).strip().splitlines()[-1:]}")
    scaled = out.with_suffix(".scaled.obj")
    scaled.write_text("\n".join([f"v {p[0]:.4f} {p[1]:.4f} {p[2]:.4f}" for p in P]
                                + ["f " + " ".join(str(c[0] + 1) for c in t) for t, _ in faces]) + "\n")
    lo = [min(p[i] for p in P) for i in range(3)]
    hi = [max(p[i] for p in P) for i in range(3)]
    warnings = []
    if ceilings or high:
        warnings.append(f"{ceilings} downward faces and {high} faces more than {ceiling} units above the floor: the high "
                        "dungeon camera would show them over the hero (leave the room open at the top)")
    if hi[1] - lo[1] < 0.5 and max(hi[0] - lo[0], hi[2] - lo[2]) < 3.0:
        warnings.append("the model is very small: check --scale (1.7 units = adult height)")
    return {"bch": str(bch), "scaled_obj": str(scaled), "materials": len(groups), "meshes": len(spec["meshes"]),
            "triangles": len(faces), "bounds": [lo, hi], "floor": floor, "warnings": warnings}


def install_level(
    obj: Path,
    out: Path,
    level_id: str,
    mod_dir: Path,
    scale: float = 1.0,
    ceiling: float = 4.0,
    rebuild_collision: bool = False,
) -> dict:
    """Build a level .bch from OBJ, stage it into mod/, save a live preview OBJ, and optionally rebuild collision."""
    import shutil

    from tools.export_mod import stage_member

    res = build(obj, out, scale=scale, ceiling=ceiling)
    bch = Path(res["bch"])
    pack_rel = f"3d/bg/{level_id}.pack"
    member = f"{level_id}.bch"
    res["staged"] = stage_member(pack_rel, member, bch, mod_dir, work_dir=ROOT / "build" / "staged")

    # Save a live preview OBJ+MTL+PNGs so the Level Editor viewport updates immediately
    preview_dir = ROOT / "build" / "level_model" / level_id / "preview"
    if preview_dir.exists():
        shutil.rmtree(preview_dir)
    preview_dir.mkdir(parents=True, exist_ok=True)
    # Export preview directly from the built BCH so the viewport matches what the 3DS loads
    from tools.model_tool import export_obj, parse_bch

    p = parse_bch(bch.read_bytes())
    for tex_name, tex_img in p.extract_textures():
        tex_img.save(preview_dir / f"{tex_name}.png")
    models = p.parse_models()
    preview_obj = preview_dir / f"{level_id}.obj"
    if models:
        obj_txt, mtl_txt = export_obj(models[0])
        preview_obj.write_text(obj_txt, encoding="utf-8")
        (preview_dir / f"{level_id}.mtl").write_text(mtl_txt, encoding="utf-8")
        # glTF beside it: "Open 3D map in Blender" prefers it (keeps alpha masks / blend modes, see
        # tools/blender_materials.py); the OBJ importer drops them
        try:
            from tools.model_tool import export_to_gltf

            export_to_gltf(models[0], preview_dir / f"{level_id}.gltf")
        except Exception as e:                       # noqa: BLE001 - the OBJ preview is enough to go on
            print(f"warning: no glTF preview: {e}", file=sys.stderr)
    else:
        shutil.copy2(Path(res["scaled_obj"]), preview_obj)
    res["preview_obj"] = str(preview_obj)

    if rebuild_collision:

        coll_cmd = [
            sys.executable,
            "-m",
            "tools.collision_gen",
            level_id,
            "--obj",
            res["scaled_obj"],
            "--stage",
            str(mod_dir),
        ]
        cr = subprocess.run(coll_cmd, capture_output=True, text=True)
        res["collision_ok"] = cr.returncode == 0
        if cr.returncode != 0:
            res.setdefault("warnings", []).append(
                f"collision rebuild failed: {(cr.stderr or cr.stdout).strip().splitlines()[-1:]}"
            )
    return res


def reset_level(level_id: str, mod_dir: Path) -> dict:
    """Remove the custom 3D map preview and restore the retail .bch in mod/ if staged."""
    import shutil

    preview_dir = ROOT / "build" / "level_model" / level_id / "preview"
    if preview_dir.exists():
        shutil.rmtree(preview_dir)
    retail_bch = ROOT / "game_data" / "packs" / "3d" / "bg" / level_id / f"{level_id}.bch"
    staged_pack = mod_dir / "romfs" / "3d" / "bg" / f"{level_id}.pack"
    if staged_pack.is_file() and retail_bch.is_file():
        from tools.export_mod import stage_member

        stage_member(f"3d/bg/{level_id}.pack", f"{level_id}.bch", retail_bch, mod_dir, work_dir=ROOT / "build" / "staged")
    return {"reset": True, "level": level_id}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("obj", type=Path, nargs="?")
    ap.add_argument("out", type=Path, nargs="?", help="output path without extension")
    ap.add_argument("--scale", type=float, default=1.0)
    ap.add_argument("--ceiling", type=float, default=4.0)
    ap.add_argument("--install-level", default="", help="stage the built .bch into mod/ for this level and save a live preview")
    ap.add_argument("--mod", type=Path, default=ROOT / "mod")
    ap.add_argument("--collision", action="store_true", help="with --install-level, also rebuild hero+monster collision from the OBJ")
    ap.add_argument("--reset-level", default="", help="remove custom 3D map preview and restore retail .bch in mod/")
    a = ap.parse_args()
    if a.reset_level:
        print(json.dumps(reset_level(a.reset_level, a.mod)))
        return 0
    if not a.obj or not a.out:
        ap.error("obj and out are required unless --reset-level is used")
    if a.install_level:
        print(json.dumps(install_level(a.obj, a.out, a.install_level, a.mod, a.scale, a.ceiling, a.collision)))
    else:
        print(json.dumps(build(a.obj, a.out, a.scale, a.ceiling)))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
