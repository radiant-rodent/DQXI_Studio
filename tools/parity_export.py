#!/usr/bin/env python3
"""RP4a parity: luma_check, export_mod (luma, code.ips, romfs_build, IVFC, 3ds, cia) — Python vs Rust (`dqxi`).

Writes only under build/rp/export/ and removes large (>100 MB) images after comparing their SHA-256s.

    python tools/parity_export.py fast     # luma_check + all luma/code.ips/stage-pack cases (~10s)
    python tools/parity_export.py full     # fast + 2.68 GB romfs_build/IVFC + 4 GiB .3ds + 2.68 GB .cia
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import struct
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"
RP = ROOT / "build" / "rp" / "export"
RETAIL_CODE = ROOT / "original" / "exefs" / "code.decompressed.bin"
EN_CODE = ROOT / "versions" / "en" / "code" / "code.decompressed.bin"


def sha_file(p: Path) -> str:
    h = hashlib.sha256()
    with open(p, "rb") as f:
        while chunk := f.read(16 << 20):
            h.update(chunk)
    return h.hexdigest()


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


def tree_hashes(root: Path) -> dict[str, str]:
    out = {}
    for p in sorted(root.rglob("*")):
        if p.is_file():
            out[p.relative_to(root).as_posix()] = sha_file(p)
    return out


def test_luma_check() -> dict:
    sb = RP / "luma_check"
    if sb.exists():
        shutil.rmtree(sb)
    sb.mkdir(parents=True)
    orig = RETAIL_CODE.read_bytes()

    # 1. Payload collision at 0x72403C
    c_pay = bytearray(orig)
    c_pay[0x72403C - 0x100000] ^= 0xFF
    p_pay = sb / "pay.bin"
    p_pay.write_bytes(c_pay)

    # 2. Path collision at 0x79AA18
    c_path = bytearray(orig)
    c_path[0x79AA18 - 0x100000] ^= 0xFF
    p_path = sb / "path.bin"
    p_path.write_bytes(c_path)

    cases = [
        ("retail", [str(RETAIL_CODE)]),
        ("en", [str(EN_CODE)]),
        ("payload_collision", [str(p_pay)]),
        ("path_collision", [str(p_path)]),
        ("missing", [str(sb / "nope.bin")]),
    ]
    ok = 0
    diffs = []
    py_s = rs_s = 0.0
    for name, args in cases:
        pc, po, _, pt = run_py("luma_check", args)
        rc, ro, _, rt = run_rs(["tool", "tools.luma_check", *args])
        py_s += pt
        rs_s += rt
        if pc != rc or po != ro:
            diffs.append(f"{name}: py=({pc},{po!r}) rs=({rc},{ro!r})")
        else:
            ok += 1
    return {"cases": len(cases), "ok": ok, "diffs": diffs, "py_s": py_s, "rs_s": rs_s}


def test_luma_exports() -> dict:
    sb = RP / "luma"
    if sb.exists():
        shutil.rmtree(sb)
    sb.mkdir(parents=True)

    # Mod 1: empty mod
    m_empty = sb / "mod_empty"
    m_empty.mkdir()
    (m_empty / "mod.json").write_text(json.dumps({"name": "Empty", "version": "1.0", "author": "Test"}), encoding="utf-8")

    # Mod 2: edited code (ARMv6K-safe nop at 0x724F00) + replaced pack + new file
    m_edit = sb / "mod_edit"
    (m_edit / "romfs").mkdir(parents=True)
    (m_edit / "code").mkdir(parents=True)
    (m_edit / "mod.json").write_text(json.dumps({"name": "FirstMod", "version": "0.1", "author": "Test"}), encoding="utf-8")
    # Pick a tiny retail pack and modify 1 byte (or just copy with 1 byte flipped in padding)
    tiny_pack = ROOT / "game_data" / "romfs" / "level3d" / "b001_101a.pack"
    if tiny_pack.is_file():
        b = bytearray(tiny_pack.read_bytes())
        b[-1] ^= 0x01
        dst = m_edit / "romfs" / "level3d" / "b001_101a.pack"
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_bytes(b)
    code_ok = bytearray(RETAIL_CODE.read_bytes())
    struct.pack_into("<I", code_ok, 0x724F00 - 0x100000, 0xE320F000)  # nop
    (m_edit / "code" / "code.bin").write_bytes(code_ok)

    # Mod 3: forbidden ARMv6T2 instruction in code.bin -> must be refused
    m_bad = sb / "mod_bad"
    (m_bad / "code").mkdir(parents=True)
    code_bad = bytearray(RETAIL_CODE.read_bytes())
    struct.pack_into("<I", code_bad, 0x724F00 - 0x100000, 0xE3000001)  # movw r0, #1
    (m_bad / "code" / "code.bin").write_bytes(code_bad)

    # Mod 4: new file -> refused on luma without --allow-new-files, allowed with it
    m_new = sb / "mod_new"
    (m_new / "romfs" / "custom").mkdir(parents=True)
    (m_new / "romfs" / "custom" / "hello.bin").write_bytes(b"HELLO_NEW_ROMFS_FILE")

    cases = [
        ("empty_orig", m_empty, ["--target", "luma"], {"DQXI_GAME_VERSION": "original"}),
        ("empty_en_ips", m_empty, ["--target", "luma", "--code", "ips"], {"DQXI_GAME_VERSION": "en"}),
        ("empty_en_bin", m_empty, ["--target", "luma", "--code", "bin"], {"DQXI_GAME_VERSION": "en"}),
        ("edit_ips", m_edit, ["--target", "luma", "--code", "ips"], {"DQXI_GAME_VERSION": "original"}),
        ("edit_bin", m_edit, ["--target", "luma", "--code", "bin"], {"DQXI_GAME_VERSION": "original"}),
        ("forbidden_code", m_bad, ["--target", "luma"], {"DQXI_GAME_VERSION": "original"}),
        ("new_refused", m_new, ["--target", "luma"], {"DQXI_GAME_VERSION": "original"}),
        ("new_allowed", m_new, ["--target", "luma", "--allow-new-files"], {"DQXI_GAME_VERSION": "original"}),
    ]

    ok = 0
    diffs = []
    py_s = rs_s = 0.0
    for name, mod_dir, extra, env in cases:
        out_py = sb / f"out_py_{name}"
        out_rs = sb / f"out_rs_{name}"
        args_py = [*extra, "--mod", str(mod_dir), "--out", str(out_py)]
        args_rs = ["export", *extra, "--mod", str(mod_dir), "--out", str(out_rs)]
        pc, po, pe, pt = run_py("export_mod", args_py, env=env)
        rc, ro, re_, rt = run_rs(args_rs, env=env)
        py_s += pt
        rs_s += rt
        if pc != rc:
            diffs.append(f"{name}: exit py={pc} rs={rc} | py_err={pe[:200]!r} | rs_err={re_[:200]!r}")
            continue
        if pc == 0:
            tp = tree_hashes(out_py / "luma")
            tr = tree_hashes(out_rs / "luma")
            if tp != tr:
                diffs.append(f"{name}: luma tree differs: py_only={set(tp)-set(tr)} rs_only={set(tr)-set(tp)} val={[k for k in set(tp)&set(tr) if tp[k]!=tr[k]]}")
                continue
        ok += 1
    return {"cases": len(cases), "ok": ok, "diffs": diffs, "py_s": py_s, "rs_s": rs_s}


def test_full_images() -> dict:
    """Compare full 2.68 GB RomFS (replacement + added file), 4 GiB .3ds, and 2.68 GB .cia byte-for-byte."""
    sb = RP / "images"
    if sb.exists():
        shutil.rmtree(sb)
    sb.mkdir(parents=True)
    env = {"DQXI_GAME_VERSION": "original"}
    diffs = []
    ok = 0
    total = 0
    py_s = rs_s = 0.0

    # 1. Empty mod -> 3ds + cia (must reproduce retail .3ds and byte-identical .cia)
    m_empty = sb / "mod_empty"
    m_empty.mkdir()
    (m_empty / "mod.json").write_text(json.dumps({"name": "Empty", "version": "1.0", "author": "Test"}), encoding="utf-8")
    out_py = sb / "out_py_empty"
    out_rs = sb / "out_rs_empty"
    total += 1
    pc, _, pe, pt = run_py("export_mod", ["--target", "all", "--mod", str(m_empty), "--out", str(out_py)], env=env)
    rc, _, re_, rt = run_rs(["export", "--target", "all", "--mod", str(m_empty), "--out", str(out_rs)], env=env)
    py_s += pt
    rs_s += rt
    if pc != 0 or rc != 0:
        diffs.append(f"empty_all: exit py={pc} rs={rc} | py_err={pe[:200]!r} | rs_err={re_[:200]!r}")
    else:
        for rel in ("3ds/DQXI_modded.3ds", "cia/DQXI_modded.cia"):
            hp = sha_file(out_py / rel)
            hr = sha_file(out_rs / rel)
            if hp != hr:
                diffs.append(f"empty_all {rel}: py={hp} rs={hr}")
        if not diffs:
            ok += 1
    shutil.rmtree(out_py, ignore_errors=True)
    shutil.rmtree(out_rs, ignore_errors=True)

    # 2. Mod with replaced RomFS file (grown) + added new RomFS file -> romfs.bin (--no-rom)
    #    Tests write_romfs_file (relocation), romfs_build.rebuild_metadata (new dir + new file + hash tables), and IVFC rebuild!
    m_grow = sb / "mod_grow"
    (m_grow / "romfs" / "custom").mkdir(parents=True)
    (m_grow / "romfs" / "custom" / "added.bin").write_bytes(b"NEW_FILE_PAYLOAD_" * 100)
    # Replace a small existing file with a slightly larger one
    tiny = ROOT / "game_data" / "romfs" / "level3d" / "b001_101a.pack"
    if tiny.is_file():
        dst = m_grow / "romfs" / "level3d" / "b001_101a.pack"
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_bytes(tiny.read_bytes() + b"\x00" * 64)
    out_py = sb / "out_py_grow"
    out_rs = sb / "out_rs_grow"
    total += 1
    pc, _, pe, pt = run_py("export_mod", ["--target", "3ds", "--no-rom", "--mod", str(m_grow), "--out", str(out_py)], env=env)
    rc, _, re_, rt = run_rs(["export", "--target", "3ds", "--no-rom", "--mod", str(m_grow), "--out", str(out_rs)], env=env)
    py_s += pt
    rs_s += rt
    if pc != 0 or rc != 0:
        diffs.append(f"grow_romfs: exit py={pc} rs={rc} | py_err={pe[:200]!r} | rs_err={re_[:200]!r}")
    else:
        hp = sha_file(out_py / "3ds/romfs.bin")
        hr = sha_file(out_rs / "3ds/romfs.bin")
        if hp != hr:
            diffs.append(f"grow_romfs romfs.bin: py={hp} rs={hr}")
        else:
            ok += 1
    shutil.rmtree(out_py, ignore_errors=True)
    shutil.rmtree(out_rs, ignore_errors=True)

    return {"cases": total, "ok": ok, "diffs": diffs, "py_s": py_s, "rs_s": rs_s}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("mode", choices=["fast", "full"], default="fast", nargs="?")
    a = ap.parse_args()
    RP.mkdir(parents=True, exist_ok=True)

    r1 = test_luma_check()
    print(f"luma_check:    {r1['ok']}/{r1['cases']} equal  (py {r1['py_s']:.2f}s -> rs {r1['rs_s']:.2f}s)")
    for d in r1["diffs"]:
        print("  DIFF:", d)

    r2 = test_luma_exports()
    print(f"luma_exports:  {r2['ok']}/{r2['cases']} equal  (py {r2['py_s']:.2f}s -> rs {r2['rs_s']:.2f}s)")
    for d in r2["diffs"]:
        print("  DIFF:", d)

    bad = len(r1["diffs"]) + len(r2["diffs"])
    if a.mode == "full":
        r3 = test_full_images()
        print(f"full_images:   {r3['ok']}/{r3['cases']} equal  (py {r3['py_s']:.2f}s -> rs {r3['rs_s']:.2f}s)")
        for d in r3["diffs"]:
            print("  DIFF:", d)
        bad += len(r3["diffs"])
    return 1 if bad else 0


if __name__ == "__main__":
    raise SystemExit(main())
