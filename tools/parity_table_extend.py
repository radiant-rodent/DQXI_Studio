"""Parity check for `dqxi table-extend` (RP3a, developer tool): the same chain of table growths run by
tools/table_extend.py and by the Rust port, each into its own test mod folder under build/rp/te/, then
every written file and every JSON report compared.

    python tools/parity_table_extend.py
"""
from __future__ import annotations

import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from tools import table_extend as T  # noqa: E402

D = ROOT / "build" / "rp" / "te"
DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"
RETAIL = ROOT / "original" / "exefs" / "code.decompressed.bin"

# (kind, a, b): map donor/name, item donor row/name, monster donor row/name, chest item row/count
STEPS = ([("map", "b002_105a", "x001_001a")]
         + [("item", "0", f"Proof herb {i}") for i in range(6)]          # the 6th crosses 2,880: save extension
         + [("monster", "467", "Proofling"), ("monster", "12", "Second")]
         + [("chest", str(i % 7), str(1 + i % 3)) for i in range(27)])   # 774 + 27 crosses 800


def python_step(mod: Path, kind: str, a: str, b: str, code: Path) -> dict:
    if kind == "map":
        return T.add_map(a, b, mod, code, work=D / "work_py")
    if kind == "item":
        return T.add_item(int(a), b, mod, code, work=D / "work_py")
    if kind == "monster":
        return T.add_monster(int(a), b, mod, code, work=D / "work_py")
    return T.add_chest(int(a), int(b), mod, code, work=D / "work_py")


def main() -> int:
    if D.exists():
        shutil.rmtree(D)
    mod_py, mod_rs = D / "mod_py", D / "mod_rs"
    diffs, t_py, t_rs = 0, 0.0, 0.0
    for i, (kind, a, b) in enumerate(STEPS):
        code_py = mod_py / "code" / "code.bin" if i else RETAIL
        code_rs = mod_rs / "code" / "code.bin" if i else RETAIL
        t = time.time()
        rep_py = json.loads(json.dumps(python_step(mod_py, kind, a, b, code_py)))
        t_py += time.time() - t
        t = time.time()
        r = subprocess.run([str(DQXI), "--root", str(ROOT), "table-extend", f"add-{kind}", a, b, str(mod_rs),
                            "--code", str(code_rs)], capture_output=True, text=True, encoding="utf-8")
        t_rs += time.time() - t
        if r.returncode:
            print(f"[DIFF] step {i} {kind}: rust failed: {r.stderr.strip()}")
            return 1
        rep_rs = json.loads(r.stdout[:r.stdout.rindex("}") + 1])
        for rep in (rep_py, rep_rs):            # the report names its mod folder
            rep.pop("files", None)
        if rep_py != rep_rs:
            print(f"[DIFF] step {i} {kind}: reports differ\n  py {rep_py}\n  rs {rep_rs}")
            diffs += 1
    files_py = {p.relative_to(mod_py).as_posix(): p for p in mod_py.rglob("*") if p.is_file()}
    files_rs = {p.relative_to(mod_rs).as_posix(): p for p in mod_rs.rglob("*") if p.is_file()}
    for rel in sorted(set(files_py) | set(files_rs)):
        if rel not in files_py or rel not in files_rs:
            print(f"[DIFF] {rel}: only in {'python' if rel in files_py else 'rust'}")
            diffs += 1
        elif files_py[rel].read_bytes() != files_rs[rel].read_bytes():
            print(f"[DIFF] {rel}: bytes differ")
            diffs += 1
    print(f"{len(STEPS)} growth steps, {len(files_py)} mod files; {diffs} differences; python {t_py:.1f}s, rust {t_rs:.1f}s")
    return 1 if diffs else 0


if __name__ == "__main__":
    raise SystemExit(main())
