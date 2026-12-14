"""Parity check for RP3d (developer tool): the Rust level writers against the Python reference.
Output goes to build/rp/levels, never game_assets/ or mod/.

    python tools/parity_levels.py records [--limit N] [--per N]      level_records.apply_ops on every level
    python tools/parity_levels.py replace [--limit N]                asset_replace --family map (edits, ops, collision, 2D, loot, encounters)

records: per level (level3d and level2d) the first --per placed objects are duplicated, deleted, duplicated with a
new position, a duplicate + delete chain, and a record imported from the next level; bytes and per-op results (or the
refusal message) must match.
"""
from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from tools import level_records  # noqa: E402
from tools.bxon_struct import StructDecoder  # noqa: E402
from tools.map_tool import candidate_objects  # noqa: E402

RP = ROOT / "build" / "rp" / "levels"
DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"


def rust(*args: str) -> tuple[subprocess.CompletedProcess, float]:
    t = time.perf_counter()
    r = subprocess.run([str(DQXI), "--root", str(ROOT), *args], capture_output=True, text=True, encoding="utf-8")
    return r, time.perf_counter() - t


def fresh(d: Path) -> Path:
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    return d


def level_files(limit: int) -> list[Path]:
    out = []
    for kind in ("level3d", "level2d"):
        base = ROOT / "game_data" / "packs" / kind
        out += sorted(p / f"{kind}.bxon" for p in base.iterdir() if (p / f"{kind}.bxon").is_file())
    return out[:limit] if limit else out


def cmd_records(a) -> int:
    d = fresh(RP / "records")
    files = level_files(a.limit)
    cases = []  # (bxon, ops)
    objs_of = {}
    for f in files:
        raw = f.read_bytes()
        try:
            objs = candidate_objects(StructDecoder(raw).decode(), raw)
        except Exception:  # noqa: BLE001
            objs = []
        objs_of[f] = objs
    for i, f in enumerate(files):
        objs = objs_of[f][: a.per]
        for k, o in enumerate(objs):
            off = o["record_offset"]
            cases.append((f, [{"op": "duplicate", "offset": off}]))
            cases.append((f, [{"op": "delete", "offset": off}]))
            if o.get("position"):
                cases.append((f, [{"op": "duplicate", "offset": off, "shape": o["shape"],
                                   "set": {"position": [v + 2.5 for v in o["position"]], "scale": [1.5, 1.5, 1.5]}}]))
            if k + 1 < len(objs):
                cases.append((f, [{"op": "duplicate", "offset": off}, {"op": "delete", "offset": objs[k + 1]["record_offset"]}]))
        # a record of the next level of the same kind
        nxt = next((g for g in files[i + 1:] if g.parent.parent == f.parent.parent and objs_of[g]), None)
        if nxt is not None:
            pack = f.parent.parent.name
            for o in objs_of[nxt][:2]:
                cases.append((f, [{"op": "import", "pack": pack, "donor": nxt.parent.name, "offset": o["record_offset"], "anchor": None}]))
    print(f"{len(files)} levels, {len(cases)} operation lists")
    py = []
    t = time.perf_counter()
    for f, ops in cases:
        try:
            out, res = level_records.apply_ops(f.read_bytes(), ops)
            py.append((out, res))
        except Exception as exc:  # noqa: BLE001
            py.append(str(exc))
    t_py = time.perf_counter() - t
    lines = []
    for n, (f, ops) in enumerate(cases):
        opf = d / f"{n:05d}.ops.json"
        opf.write_text(json.dumps(ops), encoding="utf-8")
        lines.append(f"{f}\t{opf}\t{d / f'{n:05d}.rs.bxon'}\n")
    lst = d / "batch.txt"
    lst.write_text("".join(lines), encoding="utf-8")
    r, t_rs = rust("level-records", "batch", str(lst))
    out_lines = r.stdout.splitlines()
    if len(out_lines) != len(cases):
        print(f"rust printed {len(out_lines)} lines for {len(cases)} cases\n{r.stderr[-2000:]}")
        return 1
    diffs = refused = 0
    for n, ((f, ops), p, line) in enumerate(zip(cases, py, out_lines)):
        if isinstance(p, str):
            refused += 1
            if line != f"error {p}":
                diffs += 1
                if diffs <= 15:
                    print(f"  {f.parent.name} {ops}: python refused '{p}', rust {line[:200]}")
            continue
        out, res = p
        if not line.startswith("ok ") or json.loads(line[3:]) != res or (d / f"{n:05d}.rs.bxon").read_bytes() != out:
            diffs += 1
            if diffs <= 15:
                print(f"  {f.parent.name} {ops}: differs ({line[:200]})")
    print(f"{len(cases) - diffs} / {len(cases)} equal ({refused} refused by both); python {t_py:.1f} s, rust {t_rs:.1f} s")
    return 1 if diffs else 0


# ---------------------------------------------------------------------------------------------- replace (map family)
SANDBOX = RP / "sandbox"


def make_sandbox(levels: list[str], projects: bool) -> Path:
    """build/rp/levels/sandbox: game_data linked (read only), copies of the scenes and editor projects."""
    drop_sandbox()
    SANDBOX.mkdir(parents=True)
    r = subprocess.run(["cmd", "/c", "mklink", "/J", str(SANDBOX / "game_data"), str(ROOT / "game_data")], capture_output=True, text=True)
    if r.returncode:
        raise SystemExit(f"cannot link game_data into the sandbox: {r.stdout} {r.stderr}")
    for lv in levels:
        src = ROOT / "game_assets" / "maps" / lv / "scene.json"
        if src.is_file():
            (SANDBOX / "game_assets" / "maps" / lv).mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, SANDBOX / "game_assets" / "maps" / lv / "scene.json")
    (SANDBOX / "editor_projects").mkdir()
    if projects:
        for f in ("loot_tables.json", "encounter_tables.json"):
            if (ROOT / "editor_projects" / f).is_file():
                shutil.copy2(ROOT / "editor_projects" / f, SANDBOX / "editor_projects" / f)
        # the 24h colour edits (Lighting > 24h Cycle) are global: one synthetic file for every case
        (SANDBOX / "editor_projects" / "day_cycle.json").write_text(json.dumps({"entries": [
            {"preset": 2, "phase": 1, "bg_main_amb": [0.1, 0.2, 0.3], "chara_dif": [1.0, 0.5, 0.25]},
            {"preset": 0, "phase": 3, "bg_area_dif": [0.9, 0.8, 0.7], "chara_amb": [0.0, 0.0, 1.0]},
            {"preset": 9, "phase": 0, "bg_main_amb": [5, 5, 5]}]}), encoding="utf-8")
    return SANDBOX


def drop_sandbox() -> None:
    """Unlink game_data first (rmdir on a junction removes only the link), then delete the rest."""
    if SANDBOX.exists():
        subprocess.run(["cmd", "/c", "rmdir", str(SANDBOX / "game_data")], capture_output=True)
        if (SANDBOX / "game_data").exists():
            raise SystemExit("the sandbox game_data link could not be removed; not deleting the sandbox")
        shutil.rmtree(SANDBOX)


def clear_outputs(sb: Path) -> None:
    for p in list((sb / "game_assets").rglob("*.patched.*")):
        p.unlink()
    for d in ("build", "py_mod", "rs_mod"):
        if (sb / d).exists():
            shutil.rmtree(sb / d)


def snapshot(sb: Path) -> dict:
    out = {}
    for base in (sb / "game_assets", sb / "build" / "asset_edits"):
        for p in base.rglob("*"):
            if p.is_file() and p.name != "scene.json":
                out[p.relative_to(sb).as_posix()] = p.read_bytes()
    return out


def synthetic_project(lv: str, n: int) -> dict:
    """Edits, record ops, collision, 2D edits / ops / cells / tiles for one level (whatever the level has)."""
    from tools import map2d, rcb_tool

    doc = {"format": "dqxi-map-project", "map": lv, "edits": [], "ops": []}
    scene = json.loads((ROOT / "game_assets" / "maps" / lv / "scene.json").read_text(encoding="utf-8"))
    objs = [o for o in scene.get("objects", []) if o.get("field_offsets", {}).get("position")]
    for o in objs[:3]:
        for off, v in zip(o["field_offsets"]["position"], o["position"]):
            doc["edits"].append({"offset": off, "value": v + 1.25})
        for p in o.get("props", [])[:1]:
            if p.get("editable", True) and p.get("type") in ("u8", "u16", "u32") and isinstance(p.get("value"), int):
                doc["edits"].append({"offset": p["offset"], "type": p["type"], "value": p["value"]})
    if objs:
        o = objs[n % len(objs)]
        doc["ops"].append({"op": "duplicate", "offset": o["record_offset"], "shape": o["shape"],
                           "set": {"position": [v + 3 for v in o["position"]]}})
        if len(objs) > 1:
            doc["ops"].append({"op": "delete", "offset": objs[(n + 1) % len(objs)]["record_offset"]})
    bg = rcb_tool.bg_name(lv)
    if (ROOT / "game_data" / "packs" / "3d" / "bg" / bg / f"{bg}_chit.rcb").is_file():
        doc["collision"] = [{"shape": 0, "delta": [1.0, 0.0, -0.5]}, {"shape": 1, "drop": True},
                            {"shape": 0, "delta": [0.0, 2.0, 0.0], "file": "yhit"}]
        doc["collision_boxes"] = [{"lo": [0.0, 0.0, 0.0], "hi": [1.5, 2.0, 3.25], "files": ["chit", "yhit"]}]
        doc["collision"].append({"shape": 2, "vertex_deltas": {"0": [0.5, 0.0, 0.0], "1": [0.0, 0.25, -1.0], "9999": [1.0, 1.0, 1.0]}})
        doc["collision_meshes"] = [{"verts": [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 1.5, 2.0], [2.0, 1.5, 2.0]],
                                    "tris": [[0, 1, 2], [1, 3, 2]], "files": ["chit", "yhit"], "attribute": 3},
                                   {"verts": [[5.0, 0.0, 5.0], [6.0, 0.0, 5.0], [5.0, 0.0, 6.0]], "tris": [[0, 1, 2]]}]
    bch = ROOT / "game_data" / "packs" / "3d" / "bg" / bg / f"{bg}.bch"
    if bch.is_file():
        from tools import bch_light_patch, bch_mat_patch
        from tools.model_tool import BchParser

        raw = bch.read_bytes()
        frag = [lt for lt in bch_light_patch.read_lights(raw) if lt["is_fragment"]]
        if frag:
            doc["lights"] = [{"index": frag[0]["index"], "name": frag[0]["name"], "enabled": True, "ambient": [10, 200.6, 255],
                              "diffuse": [300, 0, 127.5], "direction": [1.0, -2.0, 0.5], "position": [1.0, 2.0, 3.0]},
                             {"index": frag[-1]["index"], "ambient": [1, 2, 3]}]
        mats = bch_mat_patch.read_materials(raw)
        if mats:
            ed = [{"index": mats[0]["index"], "name": mats[0]["name"], "uv_scale": [2.0, -1.0], "uv_rot": 0.5, "uv_offset": [0.25, 0.125],
                   "light_set": 3, "tint": [255, 128, 64], "brightness": 1.5}]
            if len(mats) > 1:
                ed.append({"index": 1, "brightness": 0.5, "alpha": 0.75})
            try:
                p = BchParser(raw)
                meshes = [m for model in p.parse_models("mat_patch", dedupe=False) for m in model.meshes if m.positions and m.indices]
                mm = p._mesh_material_indices()
                hit = next(((mm[i], m.uvs[0]) for i, m in enumerate(meshes) if i < len(mm) and m.uvs), None)
            except Exception:  # noqa: BLE001
                hit = None
            if hit is not None:
                ed.append({"index": hit[0], "uv_verts": [{"orig": list(hit[1]), "delta": [0.125, -0.25]}]})
            doc["materials"] = ed
    sec = {}
    l2 = ROOT / "game_data" / "packs" / "level2d" / lv / "level2d.bxon"
    if l2.is_file():
        try:
            lev = level_records.Level(l2.read_bytes())
            arrs = [x for x in lev.arrays.values() if x.parent is not None and x.count >= 2 and x.esize <= 256]
        except Exception:  # noqa: BLE001
            arrs = []
        if arrs:
            x = arrs[n % len(arrs)]
            sec["edits"] = [{"offset": f"0x{x.block + 4:X}", "value": 7}]
            sec["ops"] = [{"op": "duplicate", "offset": f"0x{x.block:X}", "set": {"4": 9}},
                          {"op": "delete", "offset": f"0x{x.block + x.esize:X}"}]
    grids = map2d.collision(lv)
    if grids:
        g = grids[0]
        sec["cells"] = [{"offset": g["offset"], "value": 1}, {"offset": g["offset"] + 2, "value": 0}]
        sec["grid_edits"] = [{"index": 0, "depth": 1, "sub": 0x4000, "from_depth": 0, "to_depth": 1}]
        sec["new_grids"] = [{"x": 2, "y": 3, "w": 2, "h": 3, "flags": "01" * 6, "depth": 1, "grid_type": 2, "from_depth": 0, "to_depth": 1},
                            {"x": 0, "y": 0, "w": 1, "h": 2, "flags": "0203", "zones": "0001"}]
    chp = ROOT / "game_data" / "packs" / "2d" / "bg" / lv / f"{lv}.chp"
    if chp.is_file():
        chips = map2d.chp_sections(chp.read_bytes())["BlockData00/ChipInfos"][1] // 6
        sec["tiles"] = [{"index": 0, "value": 0}, {"index": 5, "value": 65535}, {"index": 6, "value": chips}]
        sec["new_chips"] = [[1, 2, 0, 0, 4]]
        if "AnimData" in map2d.chp_sections(chp.read_bytes()):
            sec["new_anims"] = [{"frames": [[8, 0, 5], [16, 0, 300]]}, {"len": 7, "frames": [[0, 8, 3]]}]
    bch2d = ROOT / "game_data" / "packs" / "2d" / "bg" / lv / f"{lv}.bch"
    if bch2d.is_file():
        from tools.bch_texture_patch import texture_infos

        names = [t["name"].lower() for t in texture_infos(bch2d.read_bytes()) if t["width"] > 16]
        tiles = []
        if any(nm.startswith(f"{lv}_rgb_".lower()) for nm in names):
            tiles.append({"kind": "rgb", "col": 1, "row": 0, "size": 16, "rgba": "ff00ff80" * 128 + "00ffff00" * 128})
        if any(nm.startswith(f"{lv}_rgba_".lower()) for nm in names):
            tiles.append({"kind": "rgba", "col": 0, "row": 1, "size": 8, "rgba": "10203040" * 64})
        if tiles:
            sec["sheet_tiles"] = tiles
    if sec:
        doc["level2d"] = sec
    return doc


def run_side(side: str, sb: Path, base: list[str]) -> tuple:
    import contextlib
    import io

    from tools import asset_replace

    clear_outputs(sb)
    argv = [x.replace("OUT", str(sb / "build" / "exports")).replace("MOD", str(sb / f"{side}_mod")) for x in base]
    t = time.perf_counter()
    if side == "py":
        o, e = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(o), contextlib.redirect_stderr(e):
            code = asset_replace.main(argv)
        out, err = o.getvalue(), e.getvalue()
    else:
        r = subprocess.run([str(DQXI), "--root", str(sb), "asset-replace", *argv], capture_output=True, text=True, encoding="utf-8")
        out, code = r.stdout, r.returncode
        err = "".join(line for line in r.stderr.splitlines(True) if not line.startswith("[dqxi "))
    dt = time.perf_counter() - t
    md = sb / f"{side}_mod"
    mods = {p.relative_to(md).as_posix(): p.read_bytes() for p in md.rglob("*") if p.is_file()} if md.exists() else {}
    return json.loads(out.strip().splitlines()[-1]), out.replace(f"{side}_mod", "MOD"), err, code, snapshot(sb), mods, dt


def cmd_replace(a) -> int:
    from tools import asset_replace, collision_gen

    base3d = ROOT / "game_data" / "packs" / "level3d"
    levels = sorted(p.name for p in base3d.iterdir() if (p / "level3d.bxon").is_file()
                    and (ROOT / "game_assets" / "maps" / p.name / "scene.json").is_file())
    step = max(1, len(levels) // a.limit) if a.limit else 1
    chosen = levels[::step][: a.limit or None]
    real = [json.loads(p.read_text(encoding="utf-8")) for p in sorted((ROOT / "editor_projects").glob("*.json"))
            if p.stem not in ("loot_tables", "encounter_tables", "level_map_overrides", "day_cycle", "effects2d")]
    real = [d for d in real if d.get("map") in levels]
    cases = [(d["map"], d, "real") for d in real] + [(lv, synthetic_project(lv, i), "synthetic") for i, lv in enumerate(chosen)]
    sb = make_sandbox(sorted({c[0] for c in cases}), projects=True)
    names = ("PROJECT_ROOT", "GAME_DATA", "ASSETS", "BUILD", "EDIT_DIR", "EXPORT_DIR")
    saved = {k: getattr(asset_replace, k) for k in names}
    saved_cg = collision_gen.ROOT
    asset_replace.PROJECT_ROOT, asset_replace.GAME_DATA, asset_replace.ASSETS = sb, sb / "game_data", sb / "game_assets"
    asset_replace.BUILD, asset_replace.EDIT_DIR, asset_replace.EXPORT_DIR = sb / "build", sb / "build" / "asset_edits", sb / "build" / "exports"
    collision_gen.ROOT = sb
    diffs = 0
    t_py = t_rs = 0.0
    try:
        for lv, doc, origin in cases:
            proj = sb / "editor_projects" / f"{lv}.json"
            proj.write_text(json.dumps(doc), encoding="utf-8")
            for action in ("inspect", "export", "replace"):
                base = [action, "--family", "map", "--asset", lv, "--json"]
                if action == "export":
                    base += ["--out", "OUT"]
                if action == "replace":
                    base += ["--file", str(proj), "--stage", "--preview", "--mod", "MOD"]
                rp, op, ep, cp, sp, mp, d1 = run_side("py", sb, base)
                rr, orr, er, cr, sr, mr, d2 = run_side("rs", sb, base)
                t_py += d1
                t_rs += d2
                norm = lambda x: json.loads(json.dumps(x).replace("py_mod", "MOD").replace("rs_mod", "MOD"))  # noqa: E731
                problems = []
                if norm(rp) != norm(rr):
                    problems.append(f"result\n      py {json.dumps(rp)[:700]}\n      rs {json.dumps(rr)[:700]}")
                if op.splitlines()[:-1] != orr.splitlines()[:-1] or ep.strip() != er.strip() or cp != cr:
                    problems.append(f"printed / exit code\n      py {ep[:300]!r} {cp}\n      rs {er[:300]!r} {cr}")
                if sp != sr:
                    problems.append(f"written files differ: {sorted(set(sp) ^ set(sr)) or [k for k in sp if sp[k] != sr.get(k)]}")
                if mp != mr:
                    problems.append(f"mod files differ: {sorted(set(mp) ^ set(mr)) or [k for k in mp if mp[k] != mr.get(k)]}")
                if problems:
                    diffs += 1
                    print(f"  {origin} {lv} {action}: " + "; ".join(problems))
                elif action == "replace":
                    parts = [k for k in ("collision", "lights", "materials", "staged", "level2d", "collision2d", "tiles2d", "sheets2d",
                                                  "loot_tables", "encounter_tables", "day_cycle") if k in rp]
                    status = "ok" if rp.get("ok") else "refused: " + rp.get("error", "")[:90]
                    print(f"  {origin:9} {lv}: equal ({status}; {', '.join(parts)})")
    finally:
        for k, v in saved.items():
            setattr(asset_replace, k, v)
        collision_gen.ROOT = saved_cg
        drop_sandbox()
    print(f"map save: {len(cases)} projects x (inspect, export, replace), {diffs} difference(s); python {t_py:.1f} s, rust {t_rs:.1f} s")
    return 1 if diffs else 0


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("records")
    r.add_argument("--limit", type=int, default=0)
    r.add_argument("--per", type=int, default=3)
    rp = sub.add_parser("replace")
    rp.add_argument("--limit", type=int, default=12)
    a = ap.parse_args()
    return {"records": cmd_records, "replace": cmd_replace}[a.cmd](a)


if __name__ == "__main__":
    raise SystemExit(main())
