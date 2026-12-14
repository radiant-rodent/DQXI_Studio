"""Parity check for the Rust table reader/writer (RP3a, developer tool): for every table with a schema, every
named field of every row as read by tools/table_edit.Table and by `dqxi table values`, and the bytes after
rewriting every scalar field with its own value (row by row, field by field, the order tests/test_tables.py uses).

    python tools/parity_table_values.py
"""
from __future__ import annotations

import hashlib
import json
import math
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from tools.table_edit import Schemas, Table  # noqa: E402

DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"


def names() -> list[str]:
    base = ROOT / "game_assets" / "tables" / "packs"
    s = Schemas()
    return [n for n in sorted(p.relative_to(base).as_posix() for p in base.rglob("*.json")) if s.get(n)]


def same(a, b) -> bool:
    if isinstance(a, float) and isinstance(b, float) and math.isnan(a) and math.isnan(b):
        return True
    return a == b and type(a) is type(b)


def main() -> int:
    tables = values = diffs = 0
    for rel in names():
        src = ROOT / "game_data" / "packs" / Path(rel).with_suffix(".bxon")
        if not src.is_file():
            continue
        t = Table(rel)
        rows = []
        for r in range(len(t)):
            row = []
            for f in t.fields():
                try:
                    v = t.read(r, f)
                except (struct.error, IndexError):
                    v = None
                row.append(v)
                if f["type"] != "string" and v is not None:
                    t.write(r, f, v)
            rows.append(row)
        py_sha = hashlib.sha256(bytes(t.raw)).hexdigest()
        out = subprocess.run([str(DQXI), "--root", str(ROOT), "table", "values", rel], capture_output=True, text=True,
                             encoding="utf-8")
        if out.returncode:
            print(f"[DIFF] {rel}: rust failed {out.stderr.strip()[-200:]}")
            diffs += 1
            continue
        rs = json.loads(out.stdout.splitlines()[0])
        tables += 1
        bad = [(r, i) for r, (a, b) in enumerate(zip(rows, rs["rows"])) for i, (x, y) in enumerate(zip(a, b)) if not same(x, y)]
        values += sum(len(r) for r in rows)
        if len(rows) != len(rs["rows"]) or bad:
            r, i = bad[0] if bad else (0, 0)
            print(f"[DIFF] {rel}: {len(bad)} values differ, first row {r} {t.fields()[i]['name']}: "
                  f"{rows[r][i]!r} vs {rs['rows'][r][i]!r}")
            diffs += 1
        if py_sha != rs["rewritten_sha256"]:
            print(f"[DIFF] {rel}: bytes after the rewrite differ")
            diffs += 1
    print(f"{tables} named tables, {values:,} values; {diffs} differences")
    return 1 if diffs else 0


if __name__ == "__main__":
    raise SystemExit(main())
