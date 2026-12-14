#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""In-game probes for the Level Editor features that the Rust Save to mod now writes (2026-12-14).

Every probe saves an editor project through `dqxi asset-replace replace --family map ... --stage` - the call
DQXI Studio's Save to mod makes in process - inside a sandbox project root (build/emu_test/rust_root: game_data
linked read only, its own editor_projects/), exports the throw-away mod and boots it headless. Evidence lands in
out/emu/probe/<name>/; nothing is written to mod/, editor_projects/ or game_assets/.

    python -m tools.emu.rust_save_probe box [control]     "+ Box" (collision_meshes) + a vertex edit, church b002_101a
    python -m tools.emu.rust_save_probe light [control]   Lighting: every fragment light of the church red
    python -m tools.emu.rust_save_probe material          Materials: every material tinted green (vertex colours)
    python -m tools.emu.rust_save_probe daycycle [control] 24h colours: all presets green, outside the church
    python -m tools.emu.rust_save_probe anim2d            2D "Add tiles" + "Animated tile > Make", Cobblestone church
    python -m tools.emu.rust_save_probe collgen           Collision > From OBJ (Rust collision_gen) on the church
    python -m tools.emu.rust_save_probe vertex            collision vertex edits only (control: box control)
    python -m tools.emu.rust_save_probe effect            2D "Make sheet from picture" + custom effect sheet record
    python -m tools.emu.rust_save_probe grids             2D grid_edits + new_grids (table rebuild loads, hero walks)
"""
from __future__ import annotations

import json
import shutil
import struct
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools.emu import level_probe as P  # noqa: E402

DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"
SB = ROOT / "build" / "emu_test" / "rust_root"
CHURCH = "b002_101a"         # Heliodor church: where Continue spawns with the user_heliodor save
CHURCH2D = "b011_105a"       # Cobblestone church (2D), save user_citra_2d


# ---------------------------------------------------------------------------------------------- sandbox
def _drop_sandbox() -> None:
    if SB.exists():
        subprocess.run(["cmd", "/c", "rmdir", str(SB / "game_data")], capture_output=True)
        if (SB / "game_data").exists():
            raise SystemExit("sandbox game_data link could not be removed; not deleting the sandbox")
        shutil.rmtree(SB)


def _sandbox(projects: dict[str, object]) -> Path:
    _drop_sandbox()
    SB.mkdir(parents=True)
    r = subprocess.run(["cmd", "/c", "mklink", "/J", str(SB / "game_data"), str(ROOT / "game_data")], capture_output=True, text=True)
    if r.returncode:
        raise SystemExit(f"cannot link game_data: {r.stdout} {r.stderr}")
    (SB / "editor_projects").mkdir()
    for name, doc in projects.items():
        (SB / "editor_projects" / name).write_text(json.dumps(doc), encoding="utf-8")
    # the Rust collision base / 2D sheets read these from game_assets when present
    (SB / "game_assets" / "maps").mkdir(parents=True)
    return SB


def rust_save(name: str, level: str, doc: dict, globals_: dict | None = None, pre=None,
              also: list[tuple[str, dict]] | None = None) -> tuple[Path, dict]:
    """Save `doc` for `level` through the Rust editor path into a fresh test workspace; returns (luma dir, result).
    `pre(sandbox)` runs first (e.g. a Studio tool that writes editor_projects/); `also` = more (level, doc) saves
    into the same workspace (other story states of a map)."""
    from tests.emu import runner as R

    out = P.OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    sb = _sandbox(globals_ or {})
    try:
        if pre:
            doc = pre(sb, doc) or doc
        ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
        result = {}
        for k, (lv, d) in enumerate([(level, doc)] + list(also or [])):
            proj = sb / "editor_projects" / f"{lv}.json"
            proj.write_text(json.dumps(d), encoding="utf-8")
            r = subprocess.run([str(DQXI), "--root", str(sb), "asset-replace", "replace", "--family", "map", "--asset", lv,
                                "--file", str(proj), "--stage", "--mod", str(ws), "--json"], capture_output=True, text=True, encoding="utf-8")
            with (out / "save_stdout.txt").open("a", encoding="utf-8") as f:
                f.write(r.stdout + "\n" + r.stderr + "\n")
            if r.returncode:
                raise SystemExit(f"Rust save failed ({r.returncode}): {r.stderr[-600:]}")
            res = json.loads(r.stdout.strip().splitlines()[-1])
            if not res.get("ok"):
                raise SystemExit(f"Rust save refused: {res}")
            if k == 0:
                result = res
        (out / "project.json").write_text(json.dumps(doc, indent=1), encoding="utf-8")
        (out / "save_result.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
        # keep what the save wrote next to the evidence
        for f in sb.joinpath("game_assets").rglob("*.patched.*"):
            dst = out / "patched" / f.name
            dst.parent.mkdir(exist_ok=True)
            shutil.copy2(f, dst)
    finally:
        _drop_sandbox()
    R.export(ws, out / "export", "bin")
    return out / "export" / "luma", result


def control_mod(name: str) -> Path:
    """The same test build with no data edits (code hook only)."""
    return P.build_mod_members(name, [])


def finish(name: str, rep: dict, extra: dict) -> int:
    res = {"probe": name, "ok": bool(rep.get("ok")) and not rep.get("crash"), "crash": rep.get("crash"), **extra,
           "field": str(P.OUT / name / "field.png"), "action_shots": rep.get("action_shots")}
    (P.OUT / name / "probe_result.json").write_text(json.dumps(res, indent=1), encoding="utf-8")
    print(json.dumps(res, indent=1))
    return 0 if res["ok"] else 1


def _tag(kind: str) -> str:
    return f"rs_{kind}_{int(time.time()) % 100000}"


# ---------------------------------------------------------------------------------------------- probes
BOX = {"lo": [1.5, 0.0, -5.0], "hi": [2.5, 3.0, -2.0]}   # the box ch_addbox_60404 proved (blocks the hero)
WALK_RIGHT = [("WALK:R", 2, 1.0), ("WALK:R", 2, 1.0)]


def _box_mesh(lo, hi) -> dict:
    verts = [[x, y, z] for x in (lo[0], hi[0]) for y in (lo[1], hi[1]) for z in (lo[2], hi[2])]
    tris = [[0, 1, 2], [1, 3, 2], [4, 6, 5], [5, 6, 7], [0, 4, 1], [1, 4, 5], [2, 3, 6], [3, 7, 6], [0, 2, 4], [2, 6, 4], [1, 5, 3], [3, 5, 7]]
    return {"verts": verts, "tris": tris, "files": ["chit", "yhit"], "attribute": 0}


def box(control: bool) -> int:
    name = _tag("box_ctl" if control else "box")
    if control:
        mod, extra = control_mod(name), {}
    else:
        # the editor's "+ Box" writes collision_meshes; a vertex edit rides along on a shape far from the walk
        doc = {"format": "dqxi-map-project", "map": CHURCH, "edits": [], "ops": [],
               "collision": [{"shape": 3, "vertex_deltas": {"0": [0.0, 0.0, 0.0625]}}],
               "collision_meshes": [_box_mesh(BOX["lo"], BOX["hi"])]}
        mod, result = rust_save(name, CHURCH, doc)
        extra = {"save": {k: result.get(k) for k in ("collision", "warnings")}}
    rep = P.run_probe(name, mod, attempts=2, save="user_heliodor", actions=WALK_RIGHT)
    return finish(name, rep, extra)


def vertex() -> int:
    """Collision vertex edits only (`vertex_deltas`, the editor's drag-vertex): the candle stand right of the altar
    (shape 16, x 3..4, z -5..-4) is stretched to x 1.5..4, z -5..-2 - the footprint of the proven box - so the
    rightward walk must stop at the altar like `box` (control: `box control` walks on)."""
    from tools import rcb_tool

    name = _tag("vertex")
    raw = (ROOT / "game_data" / "packs" / "3d" / "bg" / CHURCH / f"{CHURCH}_chit.rcb").read_bytes()
    shape = rcb_tool.sections(raw)[16]
    deltas = {}
    for k, (x, _y, z) in enumerate(shape["vertices"]):
        d = [-1.5 if abs(x - 3.0) < 1e-3 else 0.0, 0.0, 2.0 if abs(z + 4.0) < 1e-3 else 0.0]
        if any(d):
            deltas[str(k)] = d
    doc = {"format": "dqxi-map-project", "map": CHURCH, "edits": [], "ops": [],
           "collision": [{"shape": 16, "vertex_deltas": deltas}]}
    mod, result = rust_save(name, CHURCH, doc)
    rep = P.run_probe(name, mod, attempts=2, save="user_heliodor", actions=WALK_RIGHT)
    return finish(name, rep, {"vertex_deltas": deltas, "save": {k: result.get(k) for k in ("collision", "warnings")}})


def _lights(level: str) -> list[dict]:
    sys.path.insert(0, str(ROOT))
    from tools import bch_light_patch, rcb_tool

    bg = rcb_tool.bg_name(level)
    raw = (ROOT / "game_data" / "packs" / "3d" / "bg" / bg / f"{bg}.bch").read_bytes()
    return [lt for lt in bch_light_patch.read_lights(raw) if lt["is_fragment"]]


def light(control: bool) -> int:
    name = _tag("light_ctl" if control else "light")
    if control:
        mod, extra = control_mod(name), {}
    else:
        lights = _lights(CHURCH)
        doc = {"format": "dqxi-map-project", "map": CHURCH, "edits": [], "ops": [],
               "lights": [{"index": lt["index"], "name": lt["name"], "enabled": True, "ambient": [255, 0, 0], "diffuse": [255, 0, 0]} for lt in lights]}
        mod, result = rust_save(name, CHURCH, doc)
        extra = {"lights": [lt["name"] for lt in lights], "save": result.get("lights")}
    rep = P.run_probe(name, mod, attempts=2, save="user_heliodor", actions=[])
    return finish(name, rep, {**extra, "mean_rgb": _mean_rgb(P.OUT / name / "field.png")})


def material() -> int:
    from tools import bch_mat_patch, rcb_tool

    name = _tag("material")
    bg = rcb_tool.bg_name(CHURCH)
    mats = bch_mat_patch.read_materials((ROOT / "game_data" / "packs" / "3d" / "bg" / bg / f"{bg}.bch").read_bytes())
    doc = {"format": "dqxi-map-project", "map": CHURCH, "edits": [], "ops": [],
           "materials": [{"index": m["index"], "name": m["name"], "tint": [40, 255, 40], "brightness": 1.0} for m in mats]}
    mod, result = rust_save(name, CHURCH, doc)
    rep = P.run_probe(name, mod, attempts=2, save="user_heliodor", actions=[])
    return finish(name, rep, {"materials": len(mats), "save": result.get("materials"), "mean_rgb": _mean_rgb(P.OUT / name / "field.png")})


LEAVE_CHURCH = [("B", 4, 0.8), ("B", 4, 0.8), ("WALK:D", 5, 8.0), ("B", 4, 2.0)]


def daycycle(control: bool) -> int:
    name = _tag("day_ctl" if control else "day")
    if control:
        mod, extra = control_mod(name), {}
    else:
        green = {"bg_main_amb": [0.0, 1.0, 0.0], "bg_main_dif": [0.0, 1.0, 0.0], "bg_area_amb": [0.0, 1.0, 0.0],
                 "bg_area_dif": [0.0, 1.0, 0.0], "chara_amb": [0.0, 1.0, 0.0], "chara_dif": [0.0, 1.0, 0.0]}
        dc = {"entries": [{"preset": p, "phase": ph, **green} for p in range(7) for ph in range(4)]}
        doc = {"format": "dqxi-map-project", "map": CHURCH, "edits": [], "ops": []}
        mod, result = rust_save(name, CHURCH, doc, {"day_cycle.json": dc})
        extra = {"save": result.get("day_cycle")}
    rep = P.run_probe(name, mod, attempts=2, save="user_heliodor", actions=LEAVE_CHURCH)
    shots = rep.get("action_shots") or []
    return finish(name, rep, {**extra, "mean_rgb_last": _mean_rgb(Path(shots[-1])) if shots else None})


def anim2d() -> int:
    from tools import map2d

    name = _tag("anim2d")
    bg = CHURCH2D
    raw = (ROOT / "game_data" / "packs" / "2d" / "bg" / bg / f"{bg}.chp").read_bytes()
    cm = map2d.ChipMap(raw)
    anims, _depth = map2d.chip_anims(raw)
    px_a = bytearray()
    px_b = bytearray()
    for y in range(8):
        for x in range(8):
            on = (x // 2 + y // 2) % 2 == 0
            px_a += bytes([255, 0, 255, 255]) if on else bytes([0, 255, 255, 255])
            px_b += bytes([255, 255, 0, 255]) if on else bytes([0, 0, 255, 255])
    new_chip = len(cm.chips)
    top = max(a for k, a in cm.layer_starts if k == "overlay")
    sec = {"background": bg,
           # two new 8 px rgba tiles: magenta/cyan and yellow/blue checkers
           # overlay chips and animation frames use the 8 px rgba sheet: two free, transparent slots (40,1) and (41,1)
           "sheet_tiles": [{"kind": "rgba", "col": 40, "row": 1, "size": 8, "rgba": px_a.hex()},
                           {"kind": "rgba", "col": 41, "row": 1, "size": 8, "rgba": px_b.hex()}],
           # a new animation switching between them every 30 frames, and a chip that plays it
           "new_anims": [{"len": 60, "frames": [[320, 8, 30], [328, 8, 30]]}],
           "new_chips": [[40, 1, 18, len(anims) + 1, 0x10]],   # like the retail animated chips (depth 0x12, flag 0x10)
           # animated chips only ever sit on overlay layers in retail maps (0 base-layer uses in 178 maps); a base-layer
           # animated chip crashed the game (rs_anim2d_74096), so paint the last overlay layer like effect2d_probe
           "tiles": [{"index": top + (y - cm.ov_y) * cm.ov_cols + (x - cm.ov_x), "value": new_chip} for x, y in ((32, 29), (33, 29), (39, 29), (40, 29))]}  # effect2d_probe cells beside the carpet
    doc = {"format": "dqxi-map-project", "map": bg, "edits": [], "ops": [], "level2d": sec}
    mod, result = rust_save(name, bg, doc)
    rep = P.run_probe(name, mod, attempts=2, save="user_citra_2d",
                      actions=[("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 0.25), ("B", 4, 0.25), ("B", 4, 0.25), ("B", 4, 0.25)])
    counts = [_colour_counts(Path(s)) for s in (rep.get("action_shots") or [])]
    seen_a = any(c["magenta"] > 20 for c in counts)
    seen_b = any(c["yellow"] > 20 for c in counts)
    return finish(name, rep, {"save": {k: result.get(k) for k in ("tiles2d", "sheets2d")}, "colour_counts": counts,
                              "frame_a_seen": seen_a, "frame_b_seen": seen_b, "animates": seen_a and seen_b})


def effect() -> int:
    """2D custom effect sheet: Studio's "Make sheet from picture" (Rust `tools.effect2d new`, the call editor2d.rs makes)
    turns the light-ray sheet g0850a magenta, and a copy of the church's ray effect using that sheet is placed in the
    aisle (`level2d.ops` duplicate + `level2d.effect_sheets`), in both church states like effect2d_probe."""
    from PIL import Image

    from tools import map2d

    name = _tag("effect")
    levels = ("b011_105a", "b011_105d")
    png = P.OUT / f"{name}_magenta_rays.png"
    im = Image.open(ROOT / "game_assets" / "textures" / "2d_sprites" / "g0850a.png").convert("RGBA")
    r, g, b, a = im.split()
    Image.merge("RGBA", (r, b, r, a)).save(png)       # white-ish rays -> magenta tint
    made = {}

    def pre(sb: Path, doc: dict) -> dict:
        p = subprocess.run([str(DQXI), "--root", str(sb), "tool", "tools.effect2d", "new", "--stem", "g0850", "--png", str(png),
                            "--from", "g0850a"], capture_output=True, text=True, encoding="utf-8")
        if p.returncode:
            raise SystemExit(f"effect2d new failed: {p.stdout[-400:]} {p.stderr[-400:]}")
        made.update(json.loads(p.stdout.strip().splitlines()[-1]))
        sheet = made["sheet"]
        variant = ord(sheet[-1]) - ord("a")
        for lv, d in [(levels[0], doc)] + also:
            ray = next(o for o in map2d.objects(lv) if o["kind"] == "effect" and o.get("sprite_type") == "g0850")
            d["level2d"] = {"background": CHURCH2D, "effect_sheets": [sheet],
                            "ops": [{"op": "duplicate", "offset": ray["record_offset"],
                                     "set": {"0": 0xFF | variant << 8, "4": 36, "6": 31, "12": (ray["time"] & 0xFF) | 0x300}}]}
        return doc

    also = [(levels[1], {"format": "dqxi-map-project", "map": levels[1], "edits": [], "ops": []})]
    doc = {"format": "dqxi-map-project", "map": levels[0], "edits": [], "ops": []}
    mod, result = rust_save(name, levels[0], doc, pre=pre, also=also)
    rep = P.run_probe(name, mod, attempts=2, save="user_citra_2d",
                      actions=[("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 1.5), ("UP", 1, 0.3)])
    counts = [_colour_counts(Path(s)) for s in (rep.get("action_shots") or [])]
    return finish(name, rep, {"sheet": made.get("sheet"), "save": {k: result.get(k) for k in ("effects2d", "level2d", "warnings")},
                              "colour_counts": counts})


def grids() -> int:
    """2D traversal data (`level2d.grid_edits` + `new_grids`, the editor's ladder / stairs / drop-ledge tools): a
    grid edit that rewrites grid 0's own values and a new 2x2 walkable grid next to the aisle rebuild the whole
    leveldmap grid table; the church must still load and the hero still walk (traversal semantics are not judged)."""
    import struct as st

    name = _tag("grids")
    raw = (ROOT / "game_data" / "packs" / "level2d" / CHURCH2D / "leveldmap.bxon").read_bytes()
    base = 0x40 + st.unpack_from("<I", raw, 0x40)[0]
    depth, x, y, w, h, gtype, sub = st.unpack_from("<7H", raw, base + 0x2E)
    sec = {"background": CHURCH2D,
           "grid_edits": [{"index": 0, "x": x, "y": y, "depth": depth, "grid_type": gtype, "sub": sub}],
           "new_grids": [{"x": x + 1, "y": y + 1, "w": 2, "h": 2, "flags": "00" * 4, "depth": depth, "grid_type": 0}]}
    doc = {"format": "dqxi-map-project", "map": CHURCH2D, "edits": [], "ops": [], "level2d": sec}
    mod, result = rust_save(name, CHURCH2D, doc)
    rep = P.run_probe(name, mod, attempts=2, save="user_citra_2d",
                      actions=[("B", 4, 1.0), ("B", 4, 1.0), ("WALK:D", 2, 1.0), ("WALK:L", 2, 1.0)])
    return finish(name, rep, {"grid0": {"depth": depth, "x": x, "y": y, "w": w, "h": h}, "save": {k: result.get(k) for k in ("collision2d", "warnings")}})


def collgen() -> int:
    """Collision > From OBJ through the Rust collision_gen: the church's own hero collision as OBJ, regenerated
    (floor attribute kept), staged; the hero must still stand and walk in the church (no fall-through)."""
    from tools import rcb_tool
    from tests.emu import runner as R

    name = _tag("collgen")
    out = P.OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    obj = out / "church_chit.obj"
    obj.write_text(rcb_tool.to_obj(rcb_tool.sections((ROOT / "game_data" / "packs" / "3d" / "bg" / CHURCH / f"{CHURCH}_chit.rcb").read_bytes())), encoding="utf-8")
    sb = _sandbox({})
    try:
        ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
        r = subprocess.run([str(DQXI), "--root", str(sb), "tool", "tools.collision_gen", CHURCH, "--obj", str(obj), "--stage", str(ws)],
                           capture_output=True, text=True, encoding="utf-8")
        (out / "collision_gen.txt").write_text(r.stdout + "\n" + r.stderr, encoding="utf-8")
        if r.returncode:
            raise SystemExit(f"collision_gen failed: {r.stderr[-500:]}")
        gen = json.loads(r.stdout.strip().splitlines()[0])
    finally:
        _drop_sandbox()
    R.export(ws, out / "export", "bin")
    rep = P.run_probe(name, out / "export" / "luma", attempts=2, save="user_heliodor",
                      actions=[("WALK:L", 2, 1.0), ("WALK:D", 2, 1.0), ("WALK:R", 3, 1.0)])
    return finish(name, rep, {"collision_gen": gen})


# ---------------------------------------------------------------------------------------------- pixels
def _mean_rgb(png: Path) -> list[float] | None:
    from PIL import Image

    if not png.is_file():
        return None
    im = Image.open(png).convert("RGB").crop((0, 0, 400, 240))
    px = list(im.getdata())
    return [round(sum(p[i] for p in px) / len(px), 1) for i in range(3)]


def _colour_counts(png: Path) -> dict:
    from PIL import Image

    im = Image.open(png).convert("RGB").crop((0, 0, 400, 240))
    c = {"magenta": 0, "cyan": 0, "yellow": 0, "blue": 0}
    for r, g, b in im.getdata():
        if r > 180 and g < 90 and b > 180:
            c["magenta"] += 1
        elif r < 90 and g > 180 and b > 180:
            c["cyan"] += 1
        elif r > 180 and g > 180 and b < 90:
            c["yellow"] += 1
        elif r < 60 and g < 60 and b > 180:
            c["blue"] += 1
    return c


def main() -> int:
    a = sys.argv[1:]
    if not a:
        print(__doc__)
        return 2
    ctl = "control" in a[1:]
    return {"box": lambda: box(ctl), "light": lambda: light(ctl), "material": material, "daycycle": lambda: daycycle(ctl),
            "anim2d": anim2d, "collgen": collgen, "vertex": vertex, "effect": effect, "grids": grids}[a[0]]()


if __name__ == "__main__":
    raise SystemExit(main())
