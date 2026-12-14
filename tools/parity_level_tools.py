#!/usr/bin/env python3
"""RP3d part 2 parity: the separate level tools in Python (`python -m tools.X`) and Rust (`dqxi tool tools.X`).

Each side runs the same command list in a fresh sandbox (build/rp/level_tools/sandbox): `game_data`,
`game_assets/text` and `game_assets/scripts` are linked read only, the caches and scene files the tools read
are copied, `tools/` is copied so Python's ROOT is the sandbox. After every command the printed text, the exit
code and every file under the sandbox (links and tools excluded) are compared.

    python tools/parity_level_tools.py sample            # a few levels per tool (about a minute)
    python tools/parity_level_tools.py sample --only level_music
    python tools/parity_level_tools.py sweep [--limit N]  # read commands on every level (the one full run)
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RP = ROOT / "build" / "rp" / "level_tools"
SANDBOX = RP / "sandbox"
INPUTS = RP / "inputs"
DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"
LINKS = ("game_data", "game_assets/text", "game_assets/scripts", "versions", "tools/bch_build")


# ---------------------------------------------------------------------------------------------- sandbox
def link(dst: Path, src: Path) -> None:
    dst.parent.mkdir(parents=True, exist_ok=True)
    r = subprocess.run(["cmd", "/c", "mklink", "/J", str(dst), str(src)], capture_output=True, text=True)
    if r.returncode:
        raise SystemExit(f"cannot link {src} into the sandbox: {r.stdout} {r.stderr}")


def drop_sandbox() -> None:
    """Unlink the junctions first (rmdir on a junction removes only the link), then delete the rest."""
    if not SANDBOX.exists():
        return
    for rel in LINKS:
        p = SANDBOX / rel
        if p.exists() or os.path.islink(p) or os.path.isjunction(p):
            subprocess.run(["cmd", "/c", "rmdir", str(p)], capture_output=True)
        if p.exists():
            raise SystemExit(f"the sandbox link {rel} could not be removed; not deleting the sandbox")
    shutil.rmtree(SANDBOX)


def make_sandbox(levels: list[str]) -> Path:
    drop_sandbox()
    SANDBOX.mkdir(parents=True)
    shutil.copytree(ROOT / "tools", SANDBOX / "tools", ignore=shutil.ignore_patterns("__pycache__", "bch_build", "*.exe"))
    for rel in LINKS:
        link(SANDBOX / rel, ROOT / rel)
    # resolve() would follow the game_data link out of the sandbox and lose the retail base of a patched bank
    tt = SANDBOX / "tools" / "text_tool.py"
    src = tt.read_text(encoding="utf-8")
    assert "rel = path.resolve().relative_to(ROOT).as_posix()" in src
    tt.write_text(src.replace("rel = path.resolve().relative_to(ROOT).as_posix()", "rel = path.absolute().relative_to(ROOT).as_posix()"), encoding="utf-8")
    maps = SANDBOX / "game_assets" / "maps"
    maps.mkdir(parents=True, exist_ok=True)
    for f in ("area_names.json", "field_material_usage.json"):
        if (ROOT / "game_assets" / "maps" / f).is_file():
            shutil.copy2(ROOT / "game_assets" / "maps" / f, maps / f)
    for lv in levels:
        for f in ("scene.json", "level3d.source.bxon"):
            src = ROOT / "game_assets" / "maps" / lv / f
            if src.is_file():
                (maps / lv).mkdir(parents=True, exist_ok=True)
                shutil.copy2(src, maps / lv / f)
    audio = SANDBOX / "game_assets" / "audio"
    audio.mkdir(parents=True)
    for f in ("ost.json", "bgm_ids.json"):
        if (ROOT / "game_assets" / "audio" / f).is_file():
            shutil.copy2(ROOT / "game_assets" / "audio" / f, audio / f)
    (SANDBOX / "editor_projects").mkdir()
    if (ROOT / "editor_projects" / "level_map_overrides.json").is_file():
        shutil.copy2(ROOT / "editor_projects" / "level_map_overrides.json", SANDBOX / "editor_projects" / "level_map_overrides.json")
    (SANDBOX / "mod").mkdir()
    fresh = INPUTS / "text" / "banks" / "param" / "region" / "r021" / "npc_ie.json"     # dqxi text export (RP3b-proven)
    if fresh.is_file():
        (SANDBOX / "build" / "text_edits" / "param" / "region" / "r021").mkdir(parents=True)
        shutil.copy2(fresh, SANDBOX / "build" / "text_edits" / "param" / "region" / "r021" / "npc_ie.json")
    return SANDBOX


def snapshot() -> dict:
    skip = {SANDBOX / rel for rel in LINKS} | {SANDBOX / "tools"}
    out = {}
    for d, dirs, files in os.walk(SANDBOX):
        dp = Path(d)
        dirs[:] = [x for x in dirs if dp / x not in skip and x != "__pycache__"]
        for f in files:
            p = dp / f
            b = p.read_bytes()
            if f == "index.json" and dp.name == "mod_tables":
                b = re.sub(rb'"mtime_ns": \d+', b'"mtime_ns": 0', b)       # the time of the write
            if f.lower().endswith(".png"):                                # pixels, not the encoder's compression
                from PIL import Image

                with Image.open(p) as im:
                    b = f"png {im.mode} {im.size} ".encode() + im.convert("RGBA").tobytes()
            key = re.sub(r"generated_\d+\.png", "generated_N.png", p.relative_to(SANDBOX).as_posix())
            out[key] = b if len(b) < 200_000 else hashlib.sha256(b).hexdigest()
    return out


# ---------------------------------------------------------------------------------------------- runs
def run_side(side: str, module: str, args: list[str]) -> dict:
    env = dict(os.environ, PYTHONIOENCODING="utf-8")
    if side == "py":
        cmd = [sys.executable, "-m", f"tools.{module}", *args]
    else:
        cmd = [str(DQXI), "--root", str(SANDBOX), "tool", f"tools.{module}", *args]
    t = time.perf_counter()
    r = subprocess.run(cmd, cwd=SANDBOX, capture_output=True, text=True, encoding="utf-8", errors="replace", env=env)
    err = "\n".join(l for l in r.stderr.splitlines() if not l.startswith("[dqxi "))
    out = re.sub(r"generated_\d+\.png", "generated_N.png", r.stdout.replace("\r\n", "\n"))
    return {"stdout": out, "stderr": err, "code": r.returncode, "seconds": time.perf_counter() - t}


def same_error(a: dict, b: dict) -> bool:
    """SystemExit / argparse text must match; a traceback only has to be one on both sides."""
    if a["code"] != b["code"]:
        return False
    if a["code"] == 0:
        return True
    ta, tb = a["stderr"].strip(), b["stderr"].strip()
    if ta.startswith("Traceback") and tb.startswith("Traceback"):
        return True
    if ta.startswith("Traceback") or tb.startswith("Traceback"):
        # an exception: its message (the last line without "ValueError: ") has to match
        def msg(t: str) -> str:
            last = t.splitlines()[-1] if t else ""
            head, sep, rest = last.partition(": ")
            return rest if sep and head.replace(".", "").isidentifier() and head.endswith(("Error", "Exception")) else last
        return msg(ta) == msg(tb)
    if a["code"] == 2:
        return ta.splitlines()[-1].split("error: ", 1)[-1] == tb.splitlines()[-1].split("error: ", 1)[-1]
    return ta == tb


# ---------------------------------------------------------------------------------------------- cases
def obj_inputs() -> dict[str, Path]:
    """OBJ files collision_gen builds from: a retail hero collision as OBJ, and a hand-written room."""
    INPUTS.mkdir(parents=True, exist_ok=True)
    sys.path.insert(0, str(ROOT))
    from tools import rcb_tool

    out = {}
    for lv in ("d020_003a", "b002_105a"):
        secs = rcb_tool.sections((ROOT / "game_data" / "packs" / "3d" / "bg" / lv / f"{lv}_chit.rcb").read_bytes())
        p = INPUTS / f"{lv}_chit.obj"
        p.write_text(rcb_tool.to_obj(secs), encoding="utf-8")
        out[lv] = p
    room = INPUTS / "room.obj"
    room.write_text(
        "# a room: floor quad, raised ledge, four walls (one wound the other way), a roof above floor-max\n"
        "o room\nv -5 0 -5\nv 5 0 -5\nv 5 0 5\nv -5 0 5\n"
        "vt 0 0\nvt 1 0\nvt 1 1\nvn 0 1 0\n"
        "f 1/1/1 4/2/1 3/3/1 2/1/1\n"
        "v -5 3 -5\nv 5 3 -5\nv 5 3 5\nv -5 3 5\n"
        "f 1 2 6 5\nf 2 3 7 6\nf 3 4 8 7\nf 1 5 8 4\n"
        "v -1 0.25 -1\nv 1 0.25 -1\nv 1 0.25 1\nv -1 0.25 1\nf -4 -1 -2 -3\n"
        "v -5 6 -5\nv 5 6 -5\nv 5 6 5\nf -3 -1 -2\n"
        "v 0.3333333 0 0.1234567\nv 2.00005 0 0.00005\nv 0.99995 1.00005 -0.00004\nf -3 -2 -1\n",
        encoding="utf-8")
    out["room"] = room
    return out


def cases(only: str | None) -> tuple[list[str], list[tuple[str, list[str]]]]:
    mod = str(SANDBOX / "mod")
    levels = ["b011_001a", "d020_003a", "b002_105a", "t031_003a", "f001_001a", "w001_001a", "z006_002a", "b001_101b"]
    objs = obj_inputs()
    c: list[tuple[str, list[str]]] = []
    if only in (None, "level_settings"):
        for lv in levels:
            c.append(("level_settings", ["get", lv, "--mod", mod]))
        c += [
            ("level_settings", ["set", "b011_001a", "--name", "Old Cellar", "--mod", mod]),
            ("level_settings", ["set", "b011_001a", "--name", "Ünïcode 名前 ✓", "--region", "3", "--mod", mod]),
            ("level_settings", ["set", "d020_003a", "--map-type", "2", "--mod", mod]),
            ("level_settings", ["set", "d020_003a", "--region", "300", "--map-type", "-1", "--mod", mod]),
            ("level_settings", ["get", "b011_001a", "--mod", mod]),
            ("level_settings", ["set", "b011_001a", "--name", "  ", "--mod", mod]),
            ("level_settings", ["get", "zzzz_999a", "--mod", mod]),
            ("level_settings", ["get", "b011_001a", "--region", "x"]),
            ("level_settings", ["bogus", "b011_001a"]),
        ]
    if only in (None, "level_music"):
        c += [
            ("level_music", ["bgm-list"]),
            ("level_music", ["bgm-list", "--refresh"]),
            ("level_music", ["usage"]),
            ("level_music", ["stages", "--mod", mod]),
            ("level_music", ["bg2d-list", "--mod", mod]),
        ]
        for lv in levels:
            c.append(("level_music", ["get", lv, "--mod", mod]))
            c.append(("level_music", ["music-get", lv, "--mod", mod]))
        c += [
            ("level_music", ["set-stage", "d020_003a", "--stage", "689", "--mod", mod]),
            ("level_music", ["set-stage", "d020_003a", "--stage", "700", "--bg2d", "5", "--mod", mod]),
            ("level_music", ["set-stage", "b002_105a", "--stage", "689", "--no-stage", "--mod", mod]),
            ("level_music", ["get", "d020_003a", "--mod", mod]),
            ("level_music", ["set-stage", "d020_003a", "--mod", mod]),
            ("level_music", ["music-set", "b011_001a", "--bgm", "48", "--mod", mod]),
            ("level_music", ["music-set", "b011_002a", "--bgm", "49", "--night", "50", "--default-only", "--mod", mod]),
            ("level_music", ["music-set", "b011_001a", "--mod", mod]),
            ("level_music", ["music-get", "zzzz_999a", "--mod", mod]),
            ("level_music", ["scenario-get", "0", "--mod", mod]),
            ("level_music", ["scenario-get", "12", "--mod", mod]),
            ("level_music", ["scenario-set", "12", "--stage", "689", "--bgm", "48", "--mod", mod]),
            ("level_music", ["scenario-set", "13", "--bg2d", "7", "--mod", mod]),
            ("level_music", ["scenario-get", "99999", "--mod", mod]),
            ("level_music", ["stages", "--mod", mod]),
        ]
    if only in (None, "collision_gen"):
        c += [
            ("collision_gen", ["b001_101a", "--obj", str(objs["room"])]),
            ("collision_gen", ["b001_101a", "--obj", str(objs["room"]), "--floor-max", "0.1", "--wall-height", "2.5", "--stage", mod]),
            ("collision_gen", ["b002_105a", "--obj", str(objs["b002_105a"]), "--grid", "8"]),
            ("collision_gen", ["b002_105a", "--obj", str(objs["d020_003a"]), "--floor-min", "-0.5", "--grid", "5.5", "--stage", mod]),
            ("collision_gen", ["b001_101b", "--obj", str(objs["b002_105a"]), "--wall-height", "0.05"]),
            ("level_music", ["get", "b002_105a", "--mod", mod]),
            ("level_music", ["set-stage", "b002_105a", "--stage", "689", "--mod", mod]),
            ("collision_gen", ["b002_105a", "--reset"]),
            ("collision_gen", ["d020_003a", "--obj", str(objs["room"])]),
            ("collision_gen", ["b001_101a", "--obj", str(objs["room"]), "--floor-max", "-3"]),
            ("collision_gen", ["b001_101a"]),
            ("collision_gen", ["b001_101a", "--reset"]),
        ]
    if only in (None, "new_map"):
        bch = str(ROOT / "game_data" / "packs" / "3d" / "bg" / "b002_105a" / "b002_105a.bch")
        c += [
            ("new_map", ["b002_105a", "z006_002a", mod]),
            ("new_map", ["d020_003a", "z006_001a", mod, "--bch", bch]),
            ("new_map", ["b001_101a", "z006_001a", mod]),
            ("new_map", ["b002_105a", "z006_002a", "mod"]),
            ("new_map", ["b002_105a", "zz", mod]),
        ]
    if only in (None, "npc_talk"):
        cond = INPUTS / "conditions.json"
        cond.write_text(json.dumps([{"char": 16, "talk": 3, "group": 5, "min": 2, "time": 15, "first": 0},
                                    {"char": 16, "talk": 0, "group": 28, "min": 0, "time": 3}]), encoding="utf-8")
        bad = INPUTS / "conditions_bad.json"
        bad.write_text(json.dumps([{"char": 9999, "talk": 0, "group": 1, "min": 0, "time": 1}]), encoding="utf-8")
        r = subprocess.run([sys.executable, "-m", "tools.npc_ie_edit", "dump", "--region", "21", "--char", "16"], cwd=ROOT,
                           capture_output=True, text=True, encoding="utf-8")
        model = json.loads(r.stdout)
        struct_doc = INPUTS / "structure.json"
        struct_doc.write_text(json.dumps({"16": model, "17": None}, ensure_ascii=False), encoding="utf-8")
        # the bank as text_tool reads it now (the shared game_assets/text export is of the retail bank), one string edited
        from tools import text_tool as T

        doc = T.import_bank("param/region/r021/npc_ie").as_json()
        e = next(e for e in doc["entries"] if not e["location"].startswith("text@") and e["text"])
        e["text"] = e["text"][: max(1, len(e["text"]) // 2)]
        fresh = INPUTS / "text" / "banks" / "param" / "region" / "r021" / "npc_ie.json"
        fresh.parent.mkdir(parents=True, exist_ok=True)
        fresh.write_text(json.dumps(doc, ensure_ascii=False), encoding="utf-8")
        c += [
            ("npc_talk", []),
            ("npc_talk", ["set-cond", "--region", "21", "--json", str(cond)]),
            ("npc_talk", ["set-structure", "--region", "21", "--json", str(struct_doc)]),
            ("npc_talk", ["set-cond", "--region", "21", "--json", str(bad)]),
            ("npc_talk", ["set-cond", "--region", "21"]),
        ]
    if only in (None, "field_anim_map"):
        c += [
            ("field_anim_map", ["add", "m160", "--mod", mod]),
            ("field_anim_map", ["add", "m146", "--donor", "m161", "--mod", mod]),
            ("field_anim_map", ["add", "m160", "--mod", mod]),
            ("field_anim_map", ["add", "m162", "--donor", "m001", "--mod", mod]),
            ("field_anim_map", ["add", "m148", "--donor", "zz9", "--mod", mod]),
            ("field_anim_map", ["add", "m999", "--mod", mod]),
            ("field_anim_map", ["add", "m163", "--mod", "mod"]),
            ("field_anim_map", ["remove", "m163"]),
        ]
    if only in (None, "level_map_image"):
        from PIL import Image

        pics = {}
        for name, size in (("small", (37, 23)), ("wide", (300, 41))):
            im = Image.new("RGBA", size, (0, 0, 0, 0))
            px = im.load()
            for y in range(im.height):
                for x in range(im.width):
                    px[x, y] = ((x * 7) % 256, (y * 5) % 256, (x * y) % 256, 255 if (x + y) % 5 else (x * 3) % 256)
            pics[name] = INPUTS / f"map_{name}.png"
            im.save(pics[name])
        lv_png = INPUTS / "d020_003a_retail.png"          # written by the first get, read by the first set
        c += [
            ("level_map_image", ["get", "d020_003a", "--mod", mod, "--png", str(lv_png)]),
            ("level_map_image", ["get", "d001_001a", "--mod", mod]),
            ("level_map_image", ["get", "b011_001a", "--mod", mod, "--png", "build/out/b011.png"]),
            ("level_map_image", ["get", "b011_001a", "--mode", "2d", "--mod", mod]),
            ("level_map_image", ["get", "d019_005a", "--mod", mod]),
            ("level_map_image", ["set", "d020_003a", "--png", str(lv_png), "--mod", mod]),
            ("level_map_image", ["set", "d001_001a", "--png", str(pics["small"]), "--scale", "2.5", "--center", "10", "-4.25", "--mod", mod]),
            ("level_map_image", ["get", "d001_001a", "--mod", mod]),
            ("level_map_image", ["set", "b011_001a", "--png", str(pics["wide"]), "--mod", mod]),
            ("level_map_image", ["set", "b022_002a", "--png", str(pics["small"]), "--mode", "2d", "--mod", mod]),
            ("level_map_image", ["generate", "d020_003a", "--dry-run", "--preview", "build/out/gen.png", "--mod", mod]),
            ("level_map_image", ["generate", "d001_001a", "--mod", mod]),
            ("level_map_image", ["generate", "b002_105a", "--no-marks", "--mod", mod]),
            ("level_map_image", ["generate", "b011_001a", "--mode", "2d", "--mod", mod]),
            ("level_map_image", ["reset", "d001_001a", "--mod", mod]),
            ("level_map_image", ["reset", "b022_002a", "--mode", "2d", "--mod", mod]),
            ("level_map_image", ["reset", "t031_003a", "--mod", mod]),
            ("level_map_image", ["set", "d020_003a", "--mod", mod]),
            ("level_map_image", ["get", "zzzz_999a", "--mod", mod]),
        ]
    return levels, c


def cmd_sample(a) -> int:
    if not DQXI.is_file():
        raise SystemExit(f"build the CLI first: {DQXI}")
    levels, todo = cases(a.only)
    results = {}
    for side in ("py", "rs"):
        make_sandbox(levels)
        res = []
        t = time.perf_counter()
        for module, args in todo:
            r = run_side(side, module, args)
            r["files"] = snapshot()
            res.append(r)
        results[side] = (res, time.perf_counter() - t)
        drop_sandbox()
    diffs = 0
    for (module, args), p, r in zip(todo, results["py"][0], results["rs"][0]):
        problems = []
        if not same_error(p, r):
            problems.append(f"exit {p['code']} vs {r['code']}: py {p['stderr'][-300:]!r} / rs {r['stderr'][-300:]!r}")
        if p["code"] == 0 and p["stdout"] != r["stdout"]:
            problems.append(f"stdout differs:\n  py {p['stdout'][:600]}\n  rs {r['stdout'][:600]}")
        if p["files"] != r["files"]:
            keys = sorted(set(p["files"]) | set(r["files"]))
            bad = [k for k in keys if p["files"].get(k) != r["files"].get(k)]
            problems.append(f"files differ: {bad[:8]}")
            for k in bad[:2]:
                pv, rv = p["files"].get(k), r["files"].get(k)
                if isinstance(pv, bytes) and isinstance(rv, bytes):
                    at = next((i for i in range(min(len(pv), len(rv))) if pv[i] != rv[i]), min(len(pv), len(rv)))
                    problems.append(f"  {k}: sizes {len(pv)} / {len(rv)}, first difference at {at}: py {pv[max(0, at - 40):at + 80]!r} rs {rv[max(0, at - 40):at + 80]!r}")
        if problems:
            diffs += 1
            print(f"DIFF {module} {' '.join(args)}")
            for x in problems:
                print("   ", x)
    n = len(todo)
    ok = sum(1 for p in results["py"][0] if p["code"] == 0)
    if a.verbose:
        for (module, args), p in zip(todo, results["py"][0]):
            print(f"  exit {p['code']}  {module} {' '.join(args)[:110]}  {(p['stdout'] or p['stderr']).strip()[:150]!r}")
    print(f"{ok} commands succeeded, {n - ok} were refused (same message expected)")
    print(f"{n - diffs} / {n} commands equal (stdout, exit code, files); python {results['py'][1]:.1f} s, rust {results['rs'][1]:.1f} s")
    return 1 if diffs else 0


# ---------------------------------------------------------------------------------------------- sweep
PY_DRIVER = r'''
import contextlib, importlib, io, json, os, sys
sys.path.insert(0, os.getcwd())
calls = [json.loads(l) for l in open(sys.argv[1], encoding="utf-8") if l.strip()]
real = sys.stdout
for module, args in calls:
    out, err, code = io.StringIO(), io.StringIO(), 0
    sys.argv = [module + ".py", *args]
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        try:
            code = importlib.import_module("tools." + module).main() or 0
        except SystemExit as e:
            if isinstance(e.code, str):
                err.write(e.code + "\n")
                code = 1
            else:
                code = e.code or 0
        except Exception as e:  # noqa: BLE001
            err.write(f"Traceback (most recent call last):\n{type(e).__name__}: {e}\n")
            code = 1
    real.write(json.dumps({"stdout": out.getvalue(), "stderr": err.getvalue(), "code": code}) + "\n")
'''


def level_names() -> list[str]:
    sys.path.insert(0, str(ROOT))
    from tools import level_settings as LS
    import struct

    lm = (ROOT / "game_data" / "packs" / "syscmn" / "level_map.bxon").read_bytes()
    out = []
    for i in range(1454):
        base = LS.LM_BASE + i * LS.LM_ROW
        at = (base + struct.unpack_from("<I", lm, base)[0]) & 0xFFFFFFFF
        name = lm[at:at + 24].split(b"\0")[0].decode("ascii", "replace") if at < len(lm) else ""
        if name:
            out.append(name)
    return out


def cmd_sweep(a) -> int:
    """Read commands on every level (settings, battle stage, music, map picture) + map pictures drawn for a sample."""
    names = level_names()
    if a.limit:
        names = names[:: max(1, len(names) // a.limit)][: a.limit]
    mod = str(SANDBOX / "mod")
    calls = []
    for lv in names:
        calls += [["level_settings", ["get", lv, "--mod", mod]], ["level_music", ["get", lv, "--mod", mod]],
                  ["level_music", ["music-get", lv, "--mod", mod]]]
    maps = sorted(p.name for p in (ROOT / "game_data" / "romfs" / "ui" / "map").glob("*_?d.pack"))
    if a.limit:
        maps = maps[:: max(1, len(maps) // a.limit)][: a.limit]
    for m in maps:
        lv, mode = m[:-8], m[-7:-5]
        calls.append(["level_map_image", ["get", lv, "--mode", mode, "--mod", mod]])
    drawn = [m[:-8] for m in maps if m.endswith("_3d.pack")][:: 25][: a.draw]
    for i, lv in enumerate(drawn):
        # generate creates build/map_image/<level> before it saves the preview there
        calls.append(["level_map_image", ["generate", lv, "--dry-run", "--preview", f"build/map_image/{lv}/sweep.png", "--mod", mod]])
    calls += [["level_music", ["stages", "--mod", mod]], ["level_music", ["bg2d-list", "--mod", mod]], ["level_music", ["bgm-list"]],
              ["npc_talk", []]]
    RP.mkdir(parents=True, exist_ok=True)
    jobs = RP / "sweep_calls.jsonl"
    jobs.write_text("".join(json.dumps(c) + "\n" for c in calls), encoding="utf-8")
    print(f"{len(names)} levels, {len(maps)} map pictures, {len(drawn)} drawn: {len(calls)} calls", flush=True)
    res = {}
    pngs = {}
    for side in ("py", "rs"):
        make_sandbox(drawn)
        t = time.perf_counter()
        if side == "py":
            drv = RP / "sweep_driver.py"
            drv.write_text(PY_DRIVER, encoding="utf-8")
            r = subprocess.run([sys.executable, str(drv), str(jobs)], cwd=SANDBOX, capture_output=True, text=True, encoding="utf-8",
                               env=dict(os.environ, PYTHONIOENCODING="utf-8"))
        else:
            r = subprocess.run([str(DQXI), "--root", str(SANDBOX), "tool", "--batch", str(jobs)], cwd=SANDBOX, capture_output=True,
                               text=True, encoding="utf-8")
        lines = [json.loads(l) for l in r.stdout.splitlines() if l.strip()]
        if len(lines) != len(calls):
            print(f"{side}: {len(lines)} results for {len(calls)} calls; stderr {r.stderr[-800:]}")
            drop_sandbox()
            return 1
        res[side] = (lines, time.perf_counter() - t)
        pngs[side] = {k: v for k, v in snapshot().items() if k.endswith("/sweep.png")}
        print(f"{side}: {res[side][1]:.1f} s", flush=True)
        drop_sandbox()
    diffs = 0
    ok = 0
    for c, p, r in zip(calls, res["py"][0], res["rs"][0]):
        p["stdout"] = p["stdout"].replace("\r\n", "\n")
        good = same_error(p, r) and (p["code"] != 0 or p["stdout"] == r["stdout"])
        ok += p["code"] == 0
        if not good:
            diffs += 1
            if diffs <= 10:
                print(f"DIFF {c[0]} {' '.join(c[1])[:100]}\n  py {p['code']} {(p['stdout'] or p['stderr'])[:300]!r}\n  rs {r['code']} {(r['stdout'] or r['stderr'])[:300]!r}")
    png_same = pngs["py"] == pngs["rs"]
    print(f"{len(calls) - diffs} / {len(calls)} calls equal ({ok} succeeded, {len(calls) - ok} refused by both); "
          f"{len(pngs['py'])} drawn pictures {'equal' if png_same else 'DIFFER'}; python {res['py'][1]:.1f} s, rust {res['rs'][1]:.1f} s")
    return 1 if diffs or not png_same else 0


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("sample")
    s.add_argument("--only")
    s.add_argument("--verbose", action="store_true")
    w = sub.add_parser("sweep")
    w.add_argument("--limit", type=int, default=0, help="levels and map pictures (0 = all)")
    w.add_argument("--draw", type=int, default=12, help="map pictures drawn with generate --dry-run")
    a = ap.parse_args()
    return cmd_sweep(a) if a.cmd == "sweep" else cmd_sample(a)


if __name__ == "__main__":
    raise SystemExit(main())
