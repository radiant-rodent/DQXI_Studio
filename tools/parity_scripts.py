#!/usr/bin/env python3
"""RP3e parity: tools/script_build.py (+ level_events) in Python and Rust (`dqxi`).

`dump` mode, per script (every script.cnut under game_data/packs/script):
  * the `verify` row (asm / source / identical / reuse / semantic / bytes / error),
  * sha256 of the listing build, the from-scratch source build and the reuse build (+ functions_report),
  * three edited inputs written to build/rp/scripts/extra (both sides read the same files):
      mut      = the source with a new function inserted and the first `return N;` changed (reuse + no reuse)
      cut      = the first half of the source (a parse error)
      asm_edit = the listing with the first LOADINT immediate changed
`cli` mode: `compile` / `pack` / `verify --limit` / `index` / level_events through `python -m` and `dqxi tool`,
comparing printed text, exit codes and written files.

    python tools/parity_scripts.py sample                 # 3 scripts + the CLI cases (seconds)
    python tools/parity_scripts.py full [--workers 8]     # every script (the one full run)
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
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools import script_build, sqbin, squirrel_decompile  # noqa: E402

RP = ROOT / "build" / "rp" / "scripts"
EXTRA = RP / "extra"
DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"
CNUT = ROOT / "game_data" / "packs" / "script"
SAMPLE = ["a000_area", "a_000", "common"]

PROBE = """    function RP3eProbe(a, b) {
        local x = a + b * 2;
        if (x > 3) {
            x += 1;
        } else {
            x = -x;
        }
        for (local i = 0; i < 3; i++) {
            x = x - i;
        }
        switch (x) {
            case 1:
                x = 2;
                break;
            default:
                x = 0;
        }
        local t = {k = 1, [2] = "v"};
        local arr = [1, 2.5, "s", null, true];
        Foo(x, t, arr);
        return x;
    }
"""


def sha(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


def err(exc: Exception) -> str:
    text = exc.text() if isinstance(exc, script_build.BuildError) else str(exc)
    return f"ERR {type(exc).__name__}: {text}"


def build(fn, *a):
    try:
        data, info = fn(*a)
        return sha(data), info
    except Exception as exc:  # noqa: BLE001 - the error text is what is compared
        return err(exc), None


def report_rows(info):
    if info is None or "functions_report" not in info:
        return None
    return [[r["function"], r["name"], r["reused"], r.get("instructions", 0), r.get("children", 0),
             r.get("children_reused", 0)] for r in info["functions_report"]]


def verify_row(path: Path) -> dict:
    area = path.parent.name
    rel = f"script/{area}"
    row = {"asm": False, "source": False, "identical": False, "reuse": False, "semantic": False, "bytes": 0, "error": None}
    try:
        data = path.read_bytes()
        rebuilt, _ = script_build.assembly_build(sqbin.disasm(sqbin.parse(data)))
        row["asm"] = rebuilt == data
        src, _ = squirrel_decompile.decompile_bytes(data, rel)
        full, _ = script_build.source_build(src, data, reuse=False)
        try:
            sqbin.build(sqbin.parse(full))
            row["source"] = True
        except Exception:  # noqa: BLE001
            pass
        row["identical"] = full == data
        reuse, _ = script_build.source_build(src, data, reuse=True)
        row["reuse"] = reuse == data
        if row["source"]:
            try:
                back, _ = squirrel_decompile.decompile_bytes(full, rel)
                row["semantic"] = script_build._semantic_key(script_build.parse_source(back)) == \
                    script_build._semantic_key(script_build.parse_source(src))
            except script_build.BuildError:
                row["semantic"] = False
        row["bytes"] = len(data)
    except Exception as exc:  # noqa: BLE001
        text = str(exc)
        row["error"] = f"{type(exc).__name__}: {text}"
    return row


def make_extra(path: Path) -> None:
    area = path.parent.name
    data = path.read_bytes()
    src, _ = squirrel_decompile.decompile_bytes(data, f"script/{area}")
    mut = src
    end = mut.rfind("\n};")
    if end >= 0:
        mut = mut[:end + 1] + PROBE + mut[end + 1:]
    mut = re.sub(r"return (\d+);", lambda m: f"return {int(m.group(1)) + 1};", mut, count=1)
    listing = sqbin.disasm(sqbin.parse(data))
    asm = re.sub(r"(\[\s*\d+\] LOADINT\s+\d+\s+)(-?\d+)", lambda m: m.group(1) + str(int(m.group(2)) + 1), listing, count=1)
    for kind, text in (("mut", mut), ("cut", src[:len(src) // 2]), ("asm_edit", asm)):
        (EXTRA / kind).mkdir(parents=True, exist_ok=True)
        (EXTRA / kind / f"{area}.nut").write_text(text, encoding="utf-8")


def dump_one(path_str: str) -> tuple[str, dict]:
    path = Path(path_str)
    area = path.parent.name
    o = verify_row(path)
    data = path.read_bytes()
    try:
        o["asm_sha"] = build(script_build.assembly_build, sqbin.disasm(sqbin.parse(data)))[0]
    except Exception:  # noqa: BLE001
        pass
    try:
        src, _ = squirrel_decompile.decompile_bytes(data, f"script/{area}")
        o["full_sha"] = build(script_build.source_build, src, data, False)[0]
        s, info = build(script_build.source_build, src, data, True)
        o["reuse_sha"], o["reuse_report"] = s, report_rows(info)
    except Exception:  # noqa: BLE001
        pass
    for kind in ("mut", "cut", "asm_edit"):
        f = EXTRA / kind / f"{area}.nut"
        if f.is_file():
            text = f.read_text(encoding="utf-8", errors="replace")
            s, info = build(script_build.build_text, text, data, "auto", True)
            o[f"{kind}_sha"], o[f"{kind}_report"] = s, report_rows(info)
            o[f"{kind}_full_sha"] = build(script_build.build_text, text, data, "auto", False)[0]
    return area, o


def run_dump(paths: list[Path], workers: int) -> dict:
    EXTRA.mkdir(parents=True, exist_ok=True)
    for p in paths:
        make_extra(p)
    t = time.time()
    if workers > 1:
        with ProcessPoolExecutor(workers) as ex:
            py = dict(ex.map(dump_one, [str(p) for p in paths], chunksize=4))
    else:
        py = dict(dump_one(str(p)) for p in paths)
    py_s = time.time() - t
    out = RP / "rs_dump.json"
    t = time.time()
    r = subprocess.run([str(DQXI), "--root", str(ROOT), "script-parity-dump", str(out), "--extra", str(EXTRA),
                        "--only", ",".join(p.parent.name for p in paths)],
                       capture_output=True, text=True)
    rs_s = time.time() - t
    if r.returncode:
        raise SystemExit(r.stdout + r.stderr)
    rs = json.loads(out.read_text(encoding="utf-8"))
    rs = {a: v for a, v in rs.items() if a in py}
    diffs = []
    for area, pv in py.items():
        rv = rs.get(area)
        if rv is None:
            diffs.append({"area": area, "missing": "rust"})
            continue
        for k in sorted(set(pv) | set(rv)):
            if pv.get(k) != rv.get(k):
                diffs.append({"area": area, "key": k, "py": pv.get(k), "rs": rv.get(k)})
    counts = {k: sum(1 for v in py.values() if v.get(k)) for k in ("asm", "source", "identical", "reuse", "semantic")}
    return {"scripts": len(py), "python_s": round(py_s, 1), "rust_s": round(rs_s, 1), "py_counts": counts,
            "values_compared": sum(len(v) for v in py.values()), "differences": len(diffs), "diffs": diffs[:50]}


def all_paths() -> list[Path]:
    return sorted(CNUT.rglob("script.cnut"))


# ------------------------------------------------------------------------------------------------- CLI cases
def tree(base: Path) -> dict[str, str]:
    if not base.exists():
        return {}
    if base.is_file():
        return {base.name: content_sha(base)}
    return {str(p.relative_to(base)): content_sha(p) for p in sorted(base.rglob("*")) if p.is_file()}


def content_sha(p: Path) -> str:
    """sha256 of a file; a verify report without its wall time."""
    if p.suffix == ".md":
        return sha(re.sub(rb"Wall time \| [\d.]+ s", b"Wall time | X s", p.read_bytes()))
    return sha(p.read_bytes())


def run_cli(cases: list[list[str]], outputs: list[Path], env: dict | None = None) -> dict:
    results = []
    for case in cases:
        module, args = case[0], case[1:]
        row = {"case": case}
        for side in ("py", "rs"):
            for o in outputs:
                if o.is_dir():
                    shutil.rmtree(o)
                elif o.exists():
                    o.unlink()
            if side == "py":
                cmd = [sys.executable, "-m", f"tools.{module}", *args]
            else:
                cmd = [str(DQXI), "--root", str(ROOT), "tool", f"tools.{module}", *args]
            r = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
                               env={**os.environ, "PYTHONIOENCODING": "utf-8", **(env or {})})
            files = {str(o.relative_to(ROOT)): tree(o) for o in outputs}
            stdout = r.stdout
            row[side] = {"stdout": stdout, "code": r.returncode, "files": files,
                         "stderr": r.stderr if r.returncode and side == "py" else ""}
        row["equal"] = (row["py"]["stdout"], row["py"]["code"], row["py"]["files"]) == \
            (row["rs"]["stdout"], row["rs"]["code"], row["rs"]["files"])
        results.append(row)
    return {"cases": len(results), "equal": sum(r["equal"] for r in results),
            "different": [r for r in results if not r["equal"]]}


def cli_suite() -> dict:
    work = RP / "cli"
    if work.exists():
        shutil.rmtree(work)
    work.mkdir(parents=True)
    src = ROOT / "game_assets" / "scripts" / "packs" / "script" / "a_000" / "script.decompiled.nut"
    good = work / "a_000.nut"
    good.write_text(src.read_text(encoding="utf-8").replace("return 255;", "return 7;", 1), encoding="utf-8")
    bad = work / "bad.nut"
    bad.write_text("local x = ;\n", encoding="utf-8")
    listing = work / "listing.nut"
    listing.write_text(sqbin.disasm(sqbin.parse((CNUT / "a_000" / "script.cnut").read_bytes())), encoding="utf-8")
    regs = work / "regs.nut"
    regs.write_text(listing.read_text(encoding="utf-8").replace(" LOADINT      1    255", " LOADINT    200    255", 1),
                    encoding="utf-8")
    out_cnut = work / "out" / "a_000.cnut"
    mod = work / "mod"
    rel = lambda p: str(p.relative_to(ROOT))  # noqa: E731
    cases = [
        ["script_build", "compile", rel(good), "--area", "a_000", "-o", rel(out_cnut)],
        ["script_build", "compile", rel(good), "--area", "a_000", "-o", rel(out_cnut), "--json"],
        ["script_build", "compile", rel(good), "--area", "a_000", "-o", rel(out_cnut), "--json", "--no-reuse"],
        ["script_build", "compile", rel(listing), "--area", "a_000", "-o", rel(out_cnut), "--json"],
        ["script_build", "compile", rel(regs), "--area", "a_000", "-o", rel(out_cnut), "--json"],
        ["script_build", "compile", rel(bad), "--area", "a_000", "-o", rel(out_cnut)],
        ["script_build", "compile", rel(bad), "--area", "a_000", "-o", rel(out_cnut), "--json"],
        ["script_build", "compile", rel(good), "--area", "no_such_area", "-o", rel(out_cnut)],
        ["script_build", "compile", rel(work / "missing.nut"), "--area", "a_000", "--json"],
        ["script_build", "pack", rel(good), "--area", "a_000", "--mod", str(mod), "--json"],
        ["script_build", "pack", rel(good), "--area", "a_000", "--mod", str(mod)],
        ["script_build", "pack", rel(bad), "--area", "a_000", "--mod", str(mod), "--json"],
        ["script_build", "verify", "--limit", "3", "--report", rel(work / "verify.md")],
        ["script_build", "index", "--out", rel(work / "index.json")],
    ]
    outputs = [work / "out", mod, work / "verify.md", ROOT / "build" / "script_edits" / "a_000"]
    res = run_cli(cases[:-1], outputs)
    # the index carries a timestamp: compare it parsed, without "generated"
    idx = {}
    for side in ("py", "rs"):
        out = work / f"index_{side}.json"
        cmd = ([sys.executable, "-m", "tools.script_build"] if side == "py"
               else [str(DQXI), "--root", str(ROOT), "tool", "tools.script_build"]) + ["index", "--out", str(out)]
        t = time.time()
        r = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace")
        d = json.loads(out.read_text(encoding="utf-8"))
        d.pop("generated", None)
        idx[side] = (r.returncode, r.stdout.replace(str(out), "OUT"), d, round(time.time() - t, 1))
    res["index_equal"] = idx["py"][:3] == idx["rs"][:3]
    res["index_seconds"] = {"py": idx["py"][3], "rs": idx["rs"][3]}
    if not res["index_equal"]:
        res["index_stdout"] = [idx["py"][1], idx["rs"][1]]
    return res


EVENTS = {
    "d001_001a": {
        "events": [
            {"name": "Boss", "trigger": {"kind": "talk", "actor": 85}, "only_if": [{"flag": 640, "op": "==", "value": 0}],
             "steps": [{"do": "stop_music", "frames": 20}, {"do": "turn", "who": 0, "to": 85},
                       {"do": "say", "actor": 85, "block": "【会話1】"}, {"do": "say", "actor": 3},
                       {"do": "ask", "actor": 85, "yes": [{"do": "battle", "scenario": 304, "win_flag": 640},
                                                          {"do": "set_flag", "flag": 640, "value": 1}],
                        "no": [{"do": "sound", "se": 12}, {"do": "ask", "actor": 2}]},
                       {"do": "shake", "power": 0.25, "power2d": 4, "speed": "6", "frames": 10},
                       {"do": "flash"}, {"do": "fade_out", "frames": 9}, {"do": "fade_in"}, {"do": "wait", "frames": 45},
                       {"do": "zoom", "zoom": 24}, {"do": "screen_effect", "effect": 2, "frames": 5},
                       {"do": "show", "actor": 7}, {"do": "hide", "actor": 8}, {"do": "give_item", "item": 31, "count": 2},
                       {"do": "music", "bgm": 9},
                       {"do": "if", "flag": 641, "op": ">=", "value": 2, "then": [{"do": "wait"}], "else": [{"do": "warp", "map": 108, "locator": 23}]},
                       {"do": "if", "flag": 642, "op": "bogus", "then": [{"do": "script", "code": "  Foo(1)  "}]},
                       {"do": "script", "code": "if (x) {"}, {"do": "script", "code": "}"}, {"do": "unknown"}]},
            {"name": "Step", "trigger": {"kind": "step_on", "map": 17, "locator": 99}, "steps": [{"do": "battle", "scenario": 305}]},
            {"name": "Enter", "trigger": {"kind": "enter"}, "only_if": [{"flag": 7, "op": "!=", "value": 1}, {"flag": 8}],
             "steps": [{"do": "say", "actor": 1}]},
            {"name": "Enter 2", "trigger": {"kind": "enter"}, "steps": []},
        ],
        "conditions": [{"actor": 85, "visible_if": [{"flag": 640, "op": "==", "value": 0}]},
                       {"actor": 90, "visible_if": [{"flag": 5, "op": "<", "value": 3}], "hide_locator": 4},
                       {"actor": None, "visible_if": []}],
        "exits": [{"map": 108, "locator": 23, "works_if": [{"flag": 640, "op": "!=", "value": 0}]}],
    },
    "d001_002a": {"events": [{"trigger": {"kind": "talk", "actor": 4}, "steps": [{"do": "battle", "scenario": 304}]}],
                  "conditions": [{"actor": 4, "visible_if": [{"flag": 1, "value": 1}]}, {"actor": 6}]},
    "m001_001a": {"events": [{"trigger": {"kind": "talk", "actor": "12"}, "steps": [
        {"do": "wait", "frames": "abc"}, {"do": "wait", "frames": 2.9}, {"do": "shake", "power": None, "speed": True},
        {"do": "say", "actor": 1, "block": 5}, {"do": "set_flag", "flag": "7", "value": None}]}]},
    "zzz_000a": {"events": []},
}


def events_suite() -> dict:
    work = RP / "events"
    if work.exists():
        shutil.rmtree(work)
    (work / "ev").mkdir(parents=True)
    for level, d in EVENTS.items():
        (work / "ev" / f"{level}.json").write_text(json.dumps(d, ensure_ascii=False), encoding="utf-8")
    mod = work / "mod"
    cases = [["level_events", "steps"], ["level_events", "areas"], ["level_events", "show"],
             ["level_events", "show", "zzz_000a"]]
    for level in ("d001_001a", "d001_002a", "m001_001a", "d001_003a"):
        cases += [["level_events", "show", level], ["level_events", "preview", level],
                  ["level_events", "build", level, "--mod", str(mod)],
                  ["level_events", "build", level, "--stage", "--mod", str(mod)]]
    outputs = [mod, ROOT / "build" / "level_events" / "d001.nut", ROOT / "build" / "level_events" / "d001.cnut",
               ROOT / "build" / "level_events" / "m001.nut", ROOT / "build" / "level_events" / "m001.cnut",
               ROOT / "build" / "script_edits" / "d001", ROOT / "build" / "script_edits" / "m001"]
    return run_cli(cases, outputs, env={"LEVEL_EVENTS_DIR": str(work / "ev")})


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("mode", choices=["sample", "full", "cli"])
    ap.add_argument("--workers", type=int, default=8)
    ap.add_argument("--areas", default=",".join(SAMPLE))
    a = ap.parse_args()
    RP.mkdir(parents=True, exist_ok=True)
    report: dict = {}
    if a.mode in ("sample", "full"):
        paths = all_paths() if a.mode == "full" else [CNUT / x / "script.cnut" for x in a.areas.split(",")]
        report["dump"] = run_dump(paths, a.workers if a.mode == "full" else 1)
        d = report["dump"]
        print(f"dump: {d['scripts']} scripts, {d['values_compared']} values, {d['differences']} differences "
              f"(python {d['python_s']} s, rust {d['rust_s']} s); python counts {d['py_counts']}")
    if a.mode in ("sample", "cli"):
        report["cli"] = cli_suite()
        c = report["cli"]
        print(f"cli: {c['equal']} / {c['cases']} cases equal, index equal: {c['index_equal']} {c['index_seconds']}")
        report["events"] = events_suite()
        e = report["events"]
        print(f"level_events: {e['equal']} / {e['cases']} cases equal")
    out = RP / f"{a.mode}_report.json"
    out.write_text(json.dumps(report, indent=1, ensure_ascii=False), encoding="utf-8")
    print(f"report: {out}")
    bad = report.get("dump", {}).get("differences", 0) + len(report.get("cli", {}).get("different", []))
    bad += len(report.get("events", {}).get("different", []))
    bad += 0 if report.get("cli", {}).get("index_equal", True) else 1
    return 1 if bad else 0


if __name__ == "__main__":
    raise SystemExit(main())
