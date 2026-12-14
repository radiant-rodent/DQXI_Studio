#!/usr/bin/env python3
"""RP4b parity: tools/playtest_build.py, tools/azahar_install.py, and no-Python `dqxi play`.

Writes only under build/rp/play/ (never touches mod/ or the user's real %APPDATA%).
"""
from __future__ import annotations

import hashlib
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"
RP = ROOT / "build" / "rp" / "play"


def sha_file(p: Path) -> str:
    return hashlib.sha256(p.read_bytes()).hexdigest()


def tree_hashes(root: Path, skip: set[str] | None = None) -> dict[str, str]:
    skip = skip or set()
    out = {}
    for p in sorted(root.rglob("*")):
        if p.is_file():
            rel = p.relative_to(root).as_posix()
            if rel not in skip:
                out[rel] = sha_file(p)
    return out


def run_py(mod: str, args: list[str], env: dict | None = None) -> tuple[int, str, str, float]:
    e = dict(os.environ)
    e["PYTHONIOENCODING"] = "utf-8"
    if env:
        e.update(env)
    t0 = time.perf_counter()
    r = subprocess.run([sys.executable, "-m", f"tools.{mod}", *args], cwd=ROOT,
                       capture_output=True, text=True, encoding="utf-8", errors="replace", env=e)
    return r.returncode, r.stdout, r.stderr, time.perf_counter() - t0


def run_rs(cmd: list[str], env: dict | None = None) -> tuple[int, str, str, float]:
    e = dict(os.environ)
    if env:
        e.update(env)
    t0 = time.perf_counter()
    r = subprocess.run([str(DQXI), "--root", str(ROOT), *cmd], cwd=ROOT,
                       capture_output=True, text=True, encoding="utf-8", errors="replace", env=e)
    return r.returncode, r.stdout, r.stderr, time.perf_counter() - t0


def test_playtest_build() -> dict:
    sb = RP / "playtest_build"
    if sb.exists():
        shutil.rmtree(sb)
    sb.mkdir(parents=True)
    m_empty = sb / "empty_mod"
    (m_empty / "romfs").mkdir(parents=True)

    # Find a real weapon row in syscmn/item.json
    from tools.table_edit import Table
    t = Table("syscmn/item.json", (ROOT / "game_data/packs/syscmn/item.bxon").read_bytes())
    w_row = next(r for r in range(len(t)) if str(t.value(r, t.field("icon"))).startswith("w_"))

    cases = [
        ("arrive", ["--level", "b001_101a", "--at", "1,0,2"]),
        ("only_monster", ["--level", "f001_001a", "--only-monster", "3"]),
        ("only_skill", ["--only-skill", "3:1"]),
        ("weapon", ["--weapon", str(w_row)]),
        ("combined", ["--level", "f001_001a", "--at", "1.5,0,-2.5", "--only-monster", "3", "--only-skill", "3:1", "--weapon", str(w_row)]),
    ]
    ok = 0
    diffs = []
    py_s = rs_s = 0.0
    for name, flags in cases:
        out_py = sb / f"py_{name}"
        out_rs = sb / f"rs_{name}"
        pc, po, pe, pt = run_py("playtest_build", ["--mod", str(m_empty), "--out", str(out_py), *flags])
        rc, ro, re_, rt = run_rs(["tool", "tools.playtest_build", "--mod", str(m_empty), "--out", str(out_rs), *flags])
        py_s += pt
        rs_s += rt
        if pc != rc:
            diffs.append(f"{name}: exit py={pc} rs={rc} | py_err={pe!r} | rs_err={re_!r}")
            continue
        if pc == 0:
            tp = tree_hashes(out_py)
            tr = tree_hashes(out_rs)
            if tp != tr:
                diffs.append(f"{name}: files differ: py_only={set(tp)-set(tr)} rs_only={set(tr)-set(tp)} val={[k for k in set(tp)&set(tr) if tp[k]!=tr[k]]}")
                continue
        ok += 1
    return {"cases": len(cases), "ok": ok, "diffs": diffs, "py_s": py_s, "rs_s": rs_s}


def test_azahar_install() -> dict:
    sb = RP / "azahar_install"
    if sb.exists():
        shutil.rmtree(sb)
    sb.mkdir(parents=True)
    m_empty = sb / "empty_mod"
    (m_empty / "romfs").mkdir(parents=True)
    app_py = sb / "appdata_py"
    app_rs = sb / "appdata_rs"
    for app in (app_py, app_rs):
        # Seed a foreign mod in AzaharPlus to exercise backup + restore
        foreign = app / "AzaharPlus" / "load" / "mods" / "0004000000199200" / "romfs"
        foreign.mkdir(parents=True)
        (foreign / "foreign.txt").write_text("existing", encoding="utf-8")

    ok = 0
    diffs = []
    py_s = rs_s = 0.0
    steps = [
        ("status_before", ["status"]),
        ("install", ["install", "--profile", "AzaharPlus", "--mod", str(m_empty)]),
        ("status_after_install", ["status"]),
        ("remove", ["remove", "--profile", "AzaharPlus"]),
        ("status_after_remove", ["status"]),
    ]
    env_base = {"DQXI_GAME_VERSION": "original"}
    for name, args in steps:
        pc, po, pe, pt = run_py("azahar_install", args, env={**env_base, "APPDATA": str(app_py)})
        rc, ro, re_, rt = run_rs(["tool", "tools.azahar_install", *args], env={**env_base, "APPDATA": str(app_rs)})
        py_s += pt
        rs_s += rt
        if pc != rc:
            diffs.append(f"{name}: exit py={pc} rs={rc} | py_err={pe!r} | rs_err={re_!r}")
            continue
        # Compare installed romfs/exefs (ignoring timestamped .dqxi_editor and .bak- folder names)
        tp = tree_hashes(app_py / "AzaharPlus" / "load" / "mods" / "0004000000199200", skip={".dqxi_editor"})
        tr = tree_hashes(app_rs / "AzaharPlus" / "load" / "mods" / "0004000000199200", skip={".dqxi_editor"})
        if tp != tr:
            diffs.append(f"{name}: installed tree differs")
            continue
        ok += 1
    return {"cases": len(steps), "ok": ok, "diffs": diffs, "py_s": py_s, "rs_s": rs_s}


def test_nopython_play() -> dict:
    """Acceptance: export + launch portable Azahar with Python removed from PATH."""
    sb = RP / "nopy"
    if sb.exists():
        shutil.rmtree(sb)
    m_empty = sb / "mod"
    (m_empty / "romfs").mkdir(parents=True)
    out = sb / "out"
    clean_env = {k: v for k, v in os.environ.items() if k.upper() != "PATH"}
    clean_env["PATH"] = ""
    clean_env["DQXI_GAME_VERSION"] = "original"

    t0 = time.perf_counter()
    r1 = subprocess.run(
        [str(DQXI), "--root", str(ROOT), "export", "--target", "luma", "--code", "bin", "--allow-new-files",
         "--mod", str(m_empty), "--out", str(out)],
        cwd=ROOT, env=clean_env, capture_output=True, text=True, encoding="utf-8",
    )
    if r1.returncode != 0:
        return {"ok": False, "err": f"export failed: {r1.stderr}"}
    rom = ROOT / "build" / "DQXI.3ds"
    if not rom.is_file():
        from tools import local_paths as _lp
        rom = Path(str(_lp.rom()))
    play_log = sb / "play.log"
    with open(play_log, "w", encoding="utf-8") as lf:
        r2 = subprocess.run(
            [str(DQXI), "--root", str(ROOT), "play", "--rom", str(rom), "--mod", str(out / "luma")],
            cwd=ROOT, env=clean_env, stdout=lf, stderr=subprocess.STDOUT, timeout=30,
        )
    dt = time.perf_counter() - t0
    play_out = play_log.read_text(encoding="utf-8", errors="replace")
    if r2.returncode != 0:
        return {"ok": False, "err": f"play failed: {play_out}"}
    # Parse pid and verify it's running, then stop it cleanly
    pid = None
    for line in play_out.splitlines():
        if "Azahar launched (pid " in line:
            pid = int(line.split("pid ")[1].rstrip(")"))
    time.sleep(1.0)
    alive = False
    if pid:
        chk = subprocess.run(["tasklist", "/FI", f"PID eq {pid}"], capture_output=True, text=True)
        alive = str(pid) in chk.stdout
        subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
    return {"ok": alive, "pid": pid, "dt": dt, "err": "" if alive else f"pid {pid} not running"}


def main() -> int:
    RP.mkdir(parents=True, exist_ok=True)
    r1 = test_playtest_build()
    print(f"playtest_build:  {r1['ok']}/{r1['cases']} equal  (py {r1['py_s']:.2f}s -> rs {r1['rs_s']:.2f}s)")
    for d in r1["diffs"]:
        print("  DIFF:", d)
    r2 = test_azahar_install()
    print(f"azahar_install:  {r2['ok']}/{r2['cases']} equal  (py {r2['py_s']:.2f}s -> rs {r2['rs_s']:.2f}s)")
    for d in r2["diffs"]:
        print("  DIFF:", d)
    r3 = test_nopython_play()
    print(f"no-python play:  {'PASS' if r3['ok'] else 'FAIL'} (pid={r3.get('pid')}, {r3.get('dt', 0):.2f}s) {r3.get('err', '')}")
    bad = len(r1["diffs"]) + len(r2["diffs"]) + (0 if r3["ok"] else 1)
    return 1 if bad else 0


if __name__ == "__main__":
    raise SystemExit(main())
