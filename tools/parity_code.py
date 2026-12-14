#!/usr/bin/env python3
"""RP3h parity: tools/check_armv6k.py, tools/code_edit.py, tools/game_version.py — Python vs Rust (`dqxi`).

Tests every tool against Python on real game data in an isolated sandbox under build/rp/code/
(never touches mod/ or the user's versions/ state).

    python tools/parity_code.py
"""
from __future__ import annotations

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
RP = ROOT / "build" / "rp" / "code"
RETAIL_CODE = ROOT / "original" / "exefs" / "code.decompressed.bin"
EN_CODE = ROOT / "versions" / "en" / "code" / "code.decompressed.bin"


def sha(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


def run_py(root: Path, mod: str, args: list[str], stdin: str | None = None, env: dict | None = None) -> tuple[int, str, str, float]:
    e = dict(os.environ)
    e["PYTHONIOENCODING"] = "utf-8"
    if env:
        e.update(env)
    t0 = time.perf_counter()
    r = subprocess.run([sys.executable, "-m", f"tools.{mod}", *args], cwd=root, input=stdin,
                       capture_output=True, text=True, encoding="utf-8", errors="replace", env=e)
    return r.returncode, r.stdout, r.stderr, time.perf_counter() - t0


def run_rs(root: Path, mod: str, args: list[str], stdin: str | None = None, env: dict | None = None) -> tuple[int, str, str, float]:
    e = dict(os.environ)
    if env:
        e.update(env)
    t0 = time.perf_counter()
    r = subprocess.run([str(DQXI), "--root", str(root), "tool", f"tools.{mod}", *args], cwd=root, input=stdin,
                       capture_output=True, text=True, encoding="utf-8", errors="replace", env=e)
    return r.returncode, r.stdout, r.stderr, time.perf_counter() - t0


def compare_check_armv6k() -> dict:
    sb = RP / "check_armv6k"
    if sb.exists():
        shutil.rmtree(sb)
    sb.mkdir(parents=True)

    orig = RETAIL_CODE.read_bytes()

    # Synthetic patched images:
    # 1. Forbidden ARMv6T2/VFPv3 instructions at 0x100000..0x100024
    bad_code = bytearray(orig)
    forbidden = [
        0xEEB00A00,  # vmov.f32 s0, #2.0 (VFPv3)
        0xE3000001,  # movw r0, #1
        0xE3400001,  # movt r0, #1
        0xE7E00050,  # ubfx
        0xE7C00010,  # bfi
        0xE710F010,  # sdiv
        0xE0600090,  # mls
        0xE6FF0F30,  # rbit
        0xE02000B0,  # ldrd/strd w/ T
        0xEEBA0A40,  # vcvt fixed
    ]
    for i, w in enumerate(forbidden):
        struct.pack_into("<I", bad_code, i * 4, w)
    bad_bin = sb / "bad.bin"
    bad_bin.write_bytes(bad_code)

    # 2. Literal pool skip: ldr r0, [pc, #0] at 0x100000 -> literal at 0x100008 that looks like movw
    lit_code = bytearray(orig)
    struct.pack_into("<I", lit_code, 0, 0xE59F0000)
    struct.pack_into("<I", lit_code, 8, 0xE3000002)
    lit_bin = sb / "lit.bin"
    lit_bin.write_bytes(lit_code)

    # 3. Wrong size
    short_bin = sb / "short.bin"
    short_bin.write_bytes(orig[:1024])

    cases = [
        ("en_clean_text", [str(RETAIL_CODE), str(EN_CODE)]),
        ("en_clean_json", [str(RETAIL_CODE), str(EN_CODE), "--json"]),
        ("en_include_data", [str(RETAIL_CODE), str(EN_CODE), "--include-data", "--json"]),
        ("forbidden_text", [str(RETAIL_CODE), str(bad_bin)]),
        ("forbidden_json", [str(RETAIL_CODE), str(bad_bin), "--json"]),
        ("literal_skip_text", [str(RETAIL_CODE), str(lit_bin)]),
        ("literal_skip_json", [str(RETAIL_CODE), str(lit_bin), "--json"]),
        ("literal_inc_data", [str(RETAIL_CODE), str(lit_bin), "--include-data", "--json"]),
        ("size_mismatch", [str(RETAIL_CODE), str(short_bin)]),
        ("missing_file", [str(RETAIL_CODE), str(sb / "nonexistent.bin")]),
    ]

    ok = 0
    diffs = []
    py_t = rs_t = 0.0
    for name, args in cases:
        pc, po, pe, pt = run_py(ROOT, "check_armv6k", args)
        rc, ro, re_, rt = run_rs(ROOT, "check_armv6k", args)
        py_t += pt
        rs_t += rt
        if pc != rc:
            diffs.append(f"{name}: exit code py={pc} rs={rc}")
            continue
        if "--json" in args and pc in (0, 1):
            if json.loads(po) != json.loads(ro):
                diffs.append(f"{name}: JSON differs")
                continue
        elif pc in (0, 1):
            if po != ro:
                diffs.append(f"{name}: stdout differs\nPY:\n{po}\nRS:\n{ro}")
                continue
        else:
            # exit 2: both error to stderr
            if not pe.strip() or not re_.strip():
                diffs.append(f"{name}: missing stderr")
                continue
        ok += 1
    return {"cases": len(cases), "ok": ok, "diffs": diffs, "py_s": py_t, "rs_s": rs_t}


def make_code_sandbox(dst: Path) -> None:
    if dst.exists():
        shutil.rmtree(dst)
    (dst / "original" / "exefs").mkdir(parents=True)
    (dst / "decomp" / "ghidra").mkdir(parents=True)
    (dst / "versions" / "en" / "code").mkdir(parents=True)
    (dst / "mod" / "code").mkdir(parents=True)
    # Hardlink large read-only files so sandbox creation is instant
    for rel in [
        "original/exefs/code.decompressed.bin",
        "decomp/ghidra/functions_merged.jsonl",
        "versions/active.json",
        "versions/en/code/code.decompressed.bin",
        "versions/en/code_changes.json",
    ]:
        src = ROOT / rel
        if src.is_file():
            os.link(src, dst / rel)


def compare_code_edit() -> dict:
    sb_py = RP / "code_edit_py"
    sb_rs = RP / "code_edit_rs"
    make_code_sandbox(sb_py)
    make_code_sandbox(sb_rs)

    # Pick test addresses: an ARM function, a Thumb function, and an EN code cave
    en_changes = json.loads((ROOT / "versions" / "en" / "code_changes.json").read_text(encoding="utf-8"))
    cave_addr = f"0x{en_changes['caves'][0]['address']:08X}"
    arm_fn = f"0x{en_changes['functions'][0]['address']:08X}"
    # Find a Thumb function
    thumb_addr = None
    for line in (ROOT / "decomp" / "ghidra" / "functions_merged.jsonl").read_text(encoding="utf-8").splitlines():
        v = json.loads(line)
        if v.get("mode") == "thumb" and (v.get("size") or 0) >= 8:
            thumb_addr = f"0x{int(v['address'], 16):08X}"
            break

    # Test cases: read-only + stateful sequence
    ok = 0
    total = 0
    diffs = []
    py_t = rs_t = 0.0

    def check(label: str, args: list[str], stdin: str | None = None, parse_json: bool = False):
        nonlocal ok, total, py_t, rs_t
        total += 1
        # Run Python with sandbox root? Note: tools/code_edit.py uses ROOT = Path(__file__).parent.parent,
        # so for Python we run a tiny inline driver that redirects ROOT/MOD_CODE/EDITS/gv paths!
        # Wait: let's check read-only commands directly on ROOT, and stateful via patched module attrs.
        py_code = f"""
import sys
from pathlib import Path
sys.path.insert(0, {str(ROOT)!r})
from tools import code_edit as ce, game_version as gv
sb = Path({str(sb_py)!r})
gv.ROOT = sb
gv.VERSIONS = sb / 'versions'
gv.STATE = gv.VERSIONS / 'active.json'
gv.RETAIL_CODE = sb / 'original' / 'exefs' / 'code.decompressed.bin'
ce.ROOT = sb
ce.MOD_CODE = sb / 'mod' / 'code' / 'code.bin'
ce.EDITS = sb / 'mod' / 'code' / 'edits.json'
raise SystemExit(ce.main({args!r}))
"""
        t0 = time.perf_counter()
        rp = subprocess.run([sys.executable, "-c", py_code], input=stdin, capture_output=True, text=True, encoding="utf-8")
        py_t += time.perf_counter() - t0
        rc, ro, re_, rt = run_rs(sb_rs, "code_edit", args, stdin=stdin)
        rs_t += rt
        if rp.returncode != rc:
            diffs.append(f"{label}: exit py={rp.returncode} rs={rc} | py_err={rp.stderr!r} | rs_err={re_!r}")
            return
        if rp.returncode == 0:
            if parse_json:
                if json.loads(rp.stdout) != json.loads(ro):
                    diffs.append(f"{label}: json differs")
                    return
            elif rp.stdout != ro:
                diffs.append(f"{label}: stdout differs\nPY:{rp.stdout[:200]!r}\nRS:{ro[:200]!r}")
                return
        # Compare mod/code/code.bin and edits.json state
        for rel in ("mod/code/code.bin", "mod/code/edits.json"):
            fp, fr = sb_py / rel, sb_rs / rel
            if fp.is_file() != fr.is_file():
                diffs.append(f"{label}: {rel} existence differs (py={fp.is_file()} rs={fr.is_file()})")
                return
            if fp.is_file():
                if rel.endswith(".json"):
                    if json.loads(fp.read_text(encoding="utf-8")) != json.loads(fr.read_text(encoding="utf-8")):
                        diffs.append(f"{label}: {rel} json differs")
                        return
                else:
                    if fp.read_bytes() != fr.read_bytes():
                        diffs.append(f"{label}: {rel} bytes differ")
                        return
        ok += 1

    # 1. Read-only show & info on ARM fn, cave, Thumb fn
    check("show_arm_mod", ["show", arm_fn])
    check("show_arm_version", ["show", arm_fn, "--from", "version"])
    check("show_arm_original", ["show", arm_fn, "--from", "original"])
    check("show_cave", ["show", cave_addr])
    check("info_arm", ["info", arm_fn])
    check("info_arm_json", ["info", arm_fn, "--json"], parse_json=True)
    check("info_cave_json", ["info", cave_addr, "--json"], parse_json=True)
    if thumb_addr:
        check("show_thumb", ["show", thumb_addr])
        check("info_thumb_json", ["info", thumb_addr, "--json"], parse_json=True)

    # 2. Apply ARM edit via stdin + list + show --from mod
    check("apply_arm_stdin", ["apply", arm_fn, "--asm", "-"], stdin="mov r0, #1\nbx lr\n")
    check("list_after_arm", ["list"])
    check("show_after_arm", ["show", arm_fn])

    # 3. Apply ARM edit with --fill nop
    check("apply_arm_nop", ["apply", arm_fn, "--asm", "-", "--fill", "nop"], stdin="mov r0, #0\nbx lr\n")
    check("list_after_nop", ["list"])

    # 4. Forbidden ARMv6T2 instruction refused, then allowed with --force
    check("apply_forbidden_refused", ["apply", arm_fn, "--asm", "-"], stdin="movw r0, #1\nbx lr\n")
    check("apply_forbidden_force", ["apply", arm_fn, "--asm", "-", "--force"], stdin="movw r0, #1\nbx lr\n")

    # 5. Apply Thumb edit
    if thumb_addr:
        check("apply_thumb", ["apply", thumb_addr, "--asm", "-", "--fill", "nop"], stdin="movs r0, #0\nbx lr\n")
        check("list_after_thumb", ["list"])
        check("revert_thumb", ["revert", thumb_addr])

    # 6. Revert ARM edit (mod/code/code.bin and edits.json must disappear)
    check("revert_arm", ["revert", arm_fn])
    check("list_after_revert", ["list"])

    # 7. Error cases: bad address, mid-function address
    check("err_no_func", ["show", "0x00000004"])
    mid = f"0x{en_changes['functions'][0]['address'] + 4:08X}"
    check("err_mid_func", ["apply", mid, "--asm", "-"], stdin="nop\n")

    # 8. Every EN changed function and cave: info --json and show
    for f in en_changes["functions"]:
        a = f"0x{f['address']:08X}"
        check(f"en_fn_show_{a}", ["show", a])
        check(f"en_fn_info_{a}", ["info", a, "--json"], parse_json=True)
    for c in en_changes["caves"]:
        a = f"0x{c['address']:08X}"
        check(f"en_cave_show_{a}", ["show", a])
        check(f"en_cave_info_{a}", ["info", a, "--json"], parse_json=True)

    return {"cases": total, "ok": ok, "diffs": diffs, "py_s": py_t, "rs_s": rs_t}


def compare_game_version() -> dict:
    ok = 0
    total = 0
    diffs = []
    py_t = rs_t = 0.0

    # Read-only commands on real ROOT
    ro_cases = [
        ("status", ["status"], False),
        ("status_json", ["status", "--json"], True),
        ("active", ["active"], False),
        ("functions", ["functions"], False),
        ("functions_json", ["functions", "--json"], True),
    ]
    for name, args, is_json in ro_cases:
        total += 1
        pc, po, pe, pt = run_py(ROOT, "game_version", args)
        rc, ro, re_, rt = run_rs(ROOT, "game_version", args)
        py_t += pt
        rs_t += rt
        if pc != rc:
            diffs.append(f"{name}: exit py={pc} rs={rc} | py_err={pe!r} | rs_err={re_!r}")
            continue
        if is_json:
            if json.loads(po) != json.loads(ro):
                diffs.append(f"{name}: JSON differs")
                continue
        elif po != ro:
            diffs.append(f"{name}: stdout differs\nPY:\n{po[:400]}\nRS:\n{ro[:400]}")
            continue
        ok += 1

    # Sandbox switch round-trip (original <-> en) on a tiny synthetic version
    sb_py = RP / "gv_py"
    sb_rs = RP / "gv_rs"
    for sb in (sb_py, sb_rs):
        if sb.exists():
            shutil.rmtree(sb)
        (sb / "versions" / "_store").mkdir(parents=True)
        (sb / "versions" / "original").mkdir(parents=True)
        (sb / "versions" / "en").mkdir(parents=True)
        (sb / "game_data" / "romfs").mkdir(parents=True)
        (sb / "mod" / "romfs").mkdir(parents=True)
        # Create two blobs: retail and en
        d_orig = b"RETAIL_DATA_1234"
        d_en = b"ENGLISH_DATA_567"
        for d in (d_orig, d_en):
            h = sha(d)
            p = sb / "versions" / "_store" / h[:2] / h
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(d)
        (sb / "game_data" / "romfs" / "test.bin").write_bytes(d_orig)
        (sb / "versions" / "original" / "version.json").write_text(json.dumps({
            "name": "original",
            "label": "Original (retail Japanese)",
            "files": {"game_data/romfs/test.bin": sha(d_orig)},
        }, indent=1) + "\n", encoding="utf-8")
        (sb / "versions" / "en" / "version.json").write_text(json.dumps({
            "name": "en",
            "label": "English translation",
            "imported_at": "2026-11-29T00:00:00",
            "source": {"path": ""},
            "romfs_changed": ["/test.bin"],
            "code": None,
            "files": {"game_data/romfs/test.bin": sha(d_en)},
        }, indent=1) + "\n", encoding="utf-8")
        (sb / "versions" / "active.json").write_text(json.dumps({"active": "original"}, indent=1) + "\n", encoding="utf-8")
        (sb / "mod" / "romfs" / "orig_mod.txt").write_text("orig", encoding="utf-8")

    # Switch original -> en -> original on both Python and Rust
    for step, target in [("use_en", "en"), ("use_en_again", "en"), ("use_original", "original")]:
        total += 1
        py_code = f"""
import sys
from pathlib import Path
sys.path.insert(0, {str(ROOT)!r})
from tools import game_version as gv
sb = Path({str(sb_py)!r})
gv.ROOT = sb
gv.VERSIONS = sb / 'versions'
gv.STORE = gv.VERSIONS / '_store'
gv.STATE = gv.VERSIONS / 'active.json'
gv.SOURCES = gv.VERSIONS / 'sources.json'
gv.MOD = sb / 'mod'
gv._refresh_derived = lambda quiet: None
raise SystemExit(gv.main(['use', {target!r}]))
"""
        t0 = time.perf_counter()
        rp = subprocess.run([sys.executable, "-c", py_code], capture_output=True, text=True, encoding="utf-8")
        py_t += time.perf_counter() - t0
        rc, ro, re_, rt = run_rs(sb_rs, "game_version", ["use", target])
        rs_t += rt
        if rp.returncode != rc:
            diffs.append(f"{step}: exit py={rp.returncode} rs={rc} | rs_err={re_!r}")
            continue
        # Compare tracked file and mod stash
        fp = (sb_py / "game_data" / "romfs" / "test.bin").read_bytes()
        fr = (sb_rs / "game_data" / "romfs" / "test.bin").read_bytes()
        if fp != fr:
            diffs.append(f"{step}: test.bin differs")
            continue
        ap = json.loads((sb_py / "versions" / "active.json").read_text(encoding="utf-8"))["active"]
        ar = json.loads((sb_rs / "versions" / "active.json").read_text(encoding="utf-8"))["active"]
        if ap != ar:
            diffs.append(f"{step}: active differs py={ap} rs={ar}")
            continue
        ok += 1

    return {"cases": total, "ok": ok, "diffs": diffs, "py_s": py_t, "rs_s": rs_t}


def compare_game_version_import() -> dict:
    """Test `game_version import` + `use` round-trip (Python vs Rust) on a LayeredFS patch with code + RomFS edits."""
    sb_py = RP / "gv_imp_py"
    sb_rs = RP / "gv_imp_rs"
    patch_dir = RP / "gv_imp_patch"
    if patch_dir.exists():
        shutil.rmtree(patch_dir)
    luma_dir = patch_dir / "luma" / "titles" / "0004000000199200"
    (luma_dir / "romfs").mkdir(parents=True)

    # Create a patched code.bin: modify one instruction in a function + add a 2-word code cave in text_tail
    orig_code = RETAIL_CODE.read_bytes()
    patched_code = bytearray(orig_code)
    # 0x00100000: mov r0, #0 -> 0xE3A00000
    struct.pack_into("<I", patched_code, 0, 0xE3A00000)
    # 0x00724F00 (text_tail): mov r0, #1; bx lr
    tail_off = 0x00724F00 - 0x00100000
    struct.pack_into("<I", patched_code, tail_off, 0xE3A00001)
    struct.pack_into("<I", patched_code, tail_off + 4, 0xE12FFF1E)
    (luma_dir / "code.bin").write_bytes(patched_code)
    # Also include a small modified RomFS file
    (luma_dir / "romfs" / "dummy.bin").write_bytes(b"PATCHED_ROMFS_CONTENT_1234")

    for sb in (sb_py, sb_rs):
        if sb.exists():
            shutil.rmtree(sb)
        (sb / "original" / "exefs").mkdir(parents=True)
        (sb / "decomp" / "ghidra").mkdir(parents=True)
        (sb / "game_data" / "romfs").mkdir(parents=True)
        (sb / "game_data" / "packs").mkdir(parents=True)
        (sb / "game_assets" / "text").mkdir(parents=True)
        (sb / "versions").mkdir(parents=True)
        (sb / "mod" / "romfs").mkdir(parents=True)
        os.link(RETAIL_CODE, sb / "original" / "exefs" / "code.decompressed.bin")
        os.link(ROOT / "decomp" / "ghidra" / "functions_merged.jsonl", sb / "decomp" / "ghidra" / "functions_merged.jsonl")
        (sb / "game_data" / "romfs" / "dummy.bin").write_bytes(b"RETAIL_ROMFS_CONTENT_00000")

    diffs = []
    # Run Python import (redirecting globals to sb_py; skip derive_text since sandbox has no text banks)
    py_code = f"""
import sys
from pathlib import Path
sys.path.insert(0, {str(ROOT)!r})
from tools import game_version as gv
sb = Path({str(sb_py)!r})
gv.ROOT = sb
gv.VERSIONS = sb / 'versions'
gv.STORE = gv.VERSIONS / '_store'
gv.STATE = gv.VERSIONS / 'active.json'
gv.SOURCES = gv.VERSIONS / 'sources.json'
gv.RETAIL_CODE = sb / 'original' / 'exefs' / 'code.decompressed.bin'
gv.ROMFS = sb / 'game_data' / 'romfs'
gv.PACKS = sb / 'game_data' / 'packs'
gv.ARCS = sb / 'game_data' / 'arcs'
gv.ASSETS = sb / 'game_assets'
gv.MOD = sb / 'mod'
gv._refresh_derived = lambda quiet: None
gv.derive_text = lambda tmp, report: None
orig_dis = gv.derive_asm
import subprocess
def _dis(code, ch, report):
    import tempfile
    with tempfile.TemporaryDirectory(prefix='_tmp_asm_', dir=gv.VERSIONS) as td:
        td = Path(td)
        (td / 'patched.bin').write_bytes(code)
        for name, src in (('a', gv.RETAIL_CODE), ('b', td / 'patched.bin')):
            subprocess.run([sys.executable, str(Path({str(ROOT)!r}) / 'tools' / 'disasm.py'), str(src), str(td / name)],
                           cwd=Path({str(ROOT)!r}), check=True, capture_output=True)
        n = 0
        for f in (td / 'b').rglob('*.s'):
            rel = f.relative_to(td / 'b')
            a = td / 'a' / rel
            if a.is_file() and a.read_bytes() == f.read_bytes():
                continue
            ch.set(Path('asm') / rel, f.read_bytes())
            n += 1
        for seg, (start, size) in gv.PAD_SEGMENTS.items():
            blob = code[start - gv.BASE:start - gv.BASE + size]
            rel = Path('asm') / 'pad' / f'{{seg}}_tail.s'
            if blob.strip(b'\\0'):
                ch.set(rel, gv.pad_source(seg, start, blob).encode('utf-8'))
                n += 1
        report['asm_files'] = n
gv.derive_asm = _dis
raise SystemExit(gv.main(['import', 'test', '--from', {str(patch_dir)!r}, '--use']))
"""
    t0 = time.perf_counter()
    rp = subprocess.run([sys.executable, "-c", py_code], capture_output=True, text=True, encoding="utf-8")
    py_s = time.perf_counter() - t0
    from tools import local_paths as _lp
    tr_env = {"DQXI_TRANSLATE_ROOT": str(_lp.translate())}
    rc, ro, re_, rs_s = run_rs(sb_rs, "game_version", ["import", "test", "--from", str(patch_dir), "--use"], env=tr_env)
    if rp.returncode != 0 or rc != 0:
        diffs.append(f"import exit py={rp.returncode} rs={rc} | py_err={rp.stderr!r} | rs_err={re_!r}")
        return {"cases": 1, "ok": 0, "diffs": diffs, "py_s": py_s, "rs_s": rs_s}

    # Compare code.decompressed.bin
    if (sb_py / "versions/test/code/code.decompressed.bin").read_bytes() != (sb_rs / "versions/test/code/code.decompressed.bin").read_bytes():
        diffs.append("code.decompressed.bin differs")

    # Compare code_changes.json (ignoring generated_at)
    cp = json.loads((sb_py / "versions/test/code_changes.json").read_text(encoding="utf-8"))
    cr = json.loads((sb_rs / "versions/test/code_changes.json").read_text(encoding="utf-8"))
    cp.pop("generated_at", None)
    cr.pop("generated_at", None)
    if cp != cr:
        diffs.append(f"code_changes.json differs:\nPY={json.dumps(cp)[:300]}\nRS={json.dumps(cr)[:300]}")

    # Compare version.json files (excluding game_assets/text which Rust exports even when empty)
    mp = json.loads((sb_py / "versions/test/version.json").read_text(encoding="utf-8"))
    mr = json.loads((sb_rs / "versions/test/version.json").read_text(encoding="utf-8"))
    fp = {k: v for k, v in mp["files"].items() if not k.startswith("game_assets/text/")}
    fr = {k: v for k, v in mr["files"].items() if not k.startswith("game_assets/text/")}
    if fp != fr:
        diffs.append(f"version.json files differ: py_only={set(fp)-set(fr)} rs_only={set(fr)-set(fp)} val_diff={[k for k in set(fp)&set(fr) if fp[k]!=fr[k]]}")
    if mp["code"] != mr["code"]:
        diffs.append(f"version.json code meta differs: py={mp['code']} rs={mr['code']}")

    # Switch back to original on Rust and verify dummy.bin restored
    rc2, _, re2, _ = run_rs(sb_rs, "game_version", ["use", "original"])
    if rc2 != 0 or (sb_rs / "game_data/romfs/dummy.bin").read_bytes() != b"RETAIL_ROMFS_CONTENT_00000":
        diffs.append(f"use original failed: rc={rc2} err={re2!r}")

    return {"cases": 1, "ok": 0 if diffs else 1, "diffs": diffs, "py_s": py_s, "rs_s": rs_s}


def main() -> int:
    RP.mkdir(parents=True, exist_ok=True)
    r1 = compare_check_armv6k()
    print(f"check_armv6k:  {r1['ok']}/{r1['cases']} equal  (py {r1['py_s']:.2f}s -> rs {r1['rs_s']:.2f}s)")
    for d in r1["diffs"][:10]:
        print("  DIFF:", d)
    r2 = compare_code_edit()
    print(f"code_edit:     {r2['ok']}/{r2['cases']} equal  (py {r2['py_s']:.2f}s -> rs {r2['rs_s']:.2f}s)")
    for d in r2["diffs"][:10]:
        print("  DIFF:", d)
    r3 = compare_game_version()
    print(f"game_version:  {r3['ok']}/{r3['cases']} equal  (py {r3['py_s']:.2f}s -> rs {r3['rs_s']:.2f}s)")
    for d in r3["diffs"][:10]:
        print("  DIFF:", d)
    r4 = compare_game_version_import()
    print(f"gv_import:     {r4['ok']}/{r4['cases']} equal  (py {r4['py_s']:.2f}s -> rs {r4['rs_s']:.2f}s)")
    for d in r4["diffs"][:10]:
        print("  DIFF:", d)
    bad = len(r1["diffs"]) + len(r2["diffs"]) + len(r3["diffs"]) + len(r4["diffs"])
    return 1 if bad else 0


if __name__ == "__main__":
    raise SystemExit(main())
