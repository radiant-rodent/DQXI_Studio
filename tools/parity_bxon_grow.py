"""Parity check for `dqxi bxon-grow` (RP3a, developer tool): every table with a schema, grown with several
argument sets by tools/bxon_grow.py and by the Rust port; output files and printed lines compared.

    python tools/parity_bxon_grow.py
"""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from tools.table_edit import Schemas, Table  # noqa: E402

D = ROOT / "build" / "rp" / "grow"
DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"


def main() -> int:
    D.mkdir(parents=True, exist_ok=True)
    diffs = runs = 0
    for table in Schemas().names():
        t = Table(table)
        num = next((f["name"] for f in t.fields() if f["type"] in ("u16", "u32") and f["name"] != "id"), None)
        variants = [[], ["--rows", "3", "--at", "0"], ["--from-row", str(min(5, len(t) - 1))],
                    ["--rows", "3", "--at", str(len(t) // 2)]]
        if num:
            variants[2] += ["--set", f"{num}=7"]
        for i, extra in enumerate(variants):
            outs = []
            for side in ("py", "rs"):
                out = D / f"{table.replace('/', '_')}.{i}.{side}.bxon"
                out.unlink(missing_ok=True)
                cmd = ([sys.executable, "-m", "tools.bxon_grow"] if side == "py" else [str(DQXI), "--root", str(ROOT), "bxon-grow"])
                r = subprocess.run(cmd + ["--table", table, *extra, "--out", str(out)], cwd=ROOT,
                                   capture_output=True, text=True, encoding="utf-8")
                lines = [l for l in r.stdout.splitlines() if not l.startswith("[dqxi")]
                outs.append((r.returncode, [l for l in lines if "wrote" not in l],
                             out.read_bytes() if out.is_file() else None, r.stderr.strip().splitlines()[-1:] or [""]))
            runs += 1
            (cp, lp, bp, ep), (cr, lr, br, er) = outs
            if (cp == 0) != (cr == 0) or lp != lr or bp != br:
                print(f"[DIFF] {table} {extra}:\n  py {cp} {lp} {ep}\n  rs {cr} {lr} {er}")
                diffs += 1
    print(f"{runs} growths, {diffs} differences")
    return 1 if diffs else 0


if __name__ == "__main__":
    raise SystemExit(main())
