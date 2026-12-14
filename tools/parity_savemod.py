"""Parity check for `dqxi table save-mod` (RP3a, developer tool): one table member per pack, edited two
ways (same size: one byte flipped; grown: 8 bytes appended), staged by Python `export_mod.stage_member`
and by the Rust `dqxi table save-mod` into separate test mod folders under build/rp/, then compared.

    python tools/parity_savemod.py [--limit N] [--paca-only]
"""
from __future__ import annotations

import argparse
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from tools import pack as packlib  # noqa: E402
from tools.export_mod import stage_member  # noqa: E402

RP = ROOT / "build" / "rp" / "savemod"
DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"


def cases(limit: int | None, paca_only: bool) -> list[tuple[str, str]]:
    tables = ROOT / "game_assets" / "tables" / "packs"
    seen: dict[str, str] = {}
    for p in sorted(tables.rglob("*.json")):
        rel = p.relative_to(tables).as_posix()
        seen.setdefault(rel.rsplit("/", 1)[0] + ".pack", rel)
    out = []
    for pk, rel in seen.items():
        f = ROOT / "game_data" / "romfs" / pk
        if not f.is_file():
            continue
        paca = f.read_bytes()[:4] == b"PACA"
        if paca_only and not paca:
            continue
        out.append((rel, pk))
    paca = [c for c in out if (ROOT / "game_data" / "romfs" / c[1]).read_bytes()[:4] == b"PACA"]
    plain = [c for c in out if c not in paca]
    if limit:
        plain = plain[:limit]
    return paca + plain


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--limit", type=int, help="plain PACK cases (all PACA cases always run)")
    ap.add_argument("--paca-only", action="store_true")
    a = ap.parse_args()
    if RP.exists():
        shutil.rmtree(RP)
    todo = cases(a.limit, a.paca_only)
    diffs = 0
    t_py = t_rs = 0.0
    for mode in ("same", "grown"):
        for rel, pk in todo:
            member = rel.rsplit("/", 1)[1].rsplit(".", 1)[0] + ".bxon"
            p = packlib.Pack.parse((ROOT / "game_data" / "romfs" / pk).read_bytes())
            data = bytearray(next(e.data for e in p.entries if e.name == member))
            if mode == "same":
                data[len(data) // 2] ^= 0x5A
            else:
                data += b"&&&&" + bytes(range(4))
            f = RP / "in" / mode / pk.replace("/", "_") / member
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_bytes(bytes(data))
            mod_py, mod_rs = RP / f"mod_py_{mode}", RP / f"mod_rs_{mode}"
            t = time.time()
            try:
                stage_member(pk, member, f, mod_py, work_dir=RP / "staged_py")
                py_err = None
            except Exception as e:  # noqa: BLE001
                py_err = str(e)
            t_py += time.time() - t
            t = time.time()
            r = subprocess.run([str(DQXI), "--root", str(ROOT), "table", "save-mod", rel, "--patched", str(f),
                                "--mod", str(mod_rs)], capture_output=True, text=True)
            t_rs += time.time() - t
            a_f, b_f = mod_py / "romfs" / pk, mod_rs / "romfs" / pk
            if py_err or r.returncode:
                if not (py_err and r.returncode):
                    print(f"[DIFF] {mode} {pk}: python {py_err!r}, rust {r.stderr.strip()!r}")
                    diffs += 1
                continue
            if a_f.read_bytes() != b_f.read_bytes():
                print(f"[DIFF] {mode} {pk}: built packs differ ({a_f.stat().st_size} vs {b_f.stat().st_size} bytes)")
                diffs += 1
    print(f"{2 * len(todo)} stagings, {diffs} differences; python {t_py:.1f}s, rust {t_rs:.1f}s (incl. process start)")
    return 1 if diffs else 0


if __name__ == "__main__":
    raise SystemExit(main())
