"""Parity check for `dqxi table-extend editor ...` (RP3a, developer tool). Runs the editor flows (new map,
items, monster, chests, status) of tools/table_extend.py in the parity sandbox build/rp/py and the Rust port in
build/rp/rs (both hold game_data, original, game_assets/maps and a copy of tools/), compares every file they
write (mod/, editor_projects/, build/mod_tables/, the new level's game_data / game_assets files) and the printed
reports, then removes what the flows added.

    python tools/parity_table_extend_editor.py
"""
from __future__ import annotations

import json
import shutil
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
PY, RS = REPO / "build" / "rp" / "py", REPO / "build" / "rp" / "rs"
DQXI = REPO / "viewer_rs" / "target" / "release" / "dqxi.exe"
STEPS = [["map", "b002_105a", "Proof room"], ["item", "0", "Proof herb"], ["monster", "467", "Proofling"],
         ["chest", "5", "2"], ["chest", "65535", "", "--gold", "120"], ["status"]]
WATCH = ["mod", "editor_projects", "build/mod_tables"]


def snapshot(root: Path) -> dict[str, bytes]:
    out = {}
    for w in WATCH:
        for p in (root / w).rglob("*"):
            if p.is_file():
                out[p.relative_to(root).as_posix()] = p.read_bytes()
    return out


def new_level_files(root: Path, name: str) -> dict[str, bytes]:
    out = {}
    for base in (root / "game_data", root / "game_assets" / "maps"):
        for p in base.rglob(f"*{name}*"):
            for f in ([p] if p.is_file() else p.rglob("*")):
                if f.is_file():
                    out[f.relative_to(root).as_posix()] = f.read_bytes()
    return out


def clean(root: Path, name: str | None) -> None:
    for w in WATCH:
        shutil.rmtree(root / w, ignore_errors=True)
    if name:
        for base in (root / "game_data", root / "game_assets" / "maps"):
            for p in list(base.rglob(f"*{name}*")):
                shutil.rmtree(p) if p.is_dir() else p.unlink(missing_ok=True)


def norm(rel: str, data: bytes) -> object:
    if rel.endswith("index.json"):                      # sizes are compared; mtimes differ by nature
        d = json.loads(data)
        return {k: {kk: vv for kk, vv in v.items() if kk != "mtime_ns"} for k, v in d.items()}
    return data


def main() -> int:
    for root in (PY, RS):
        clean(root, None)
    diffs = 0
    name = None
    for step in STEPS:
        rp = subprocess.run([sys.executable, "-m", "tools.table_extend", "editor", *step], cwd=PY,
                            capture_output=True, text=True, encoding="utf-8")
        rr = subprocess.run([str(DQXI), "--root", str(RS), "table-extend", "editor", *step], cwd=RS,
                            capture_output=True, text=True, encoding="utf-8")
        if rp.returncode or rr.returncode:
            print(f"[{'DIFF' if bool(rp.returncode) != bool(rr.returncode) else 'both fail'}] {step}: "
                  f"python {rp.stderr.strip()[-200:]!r} rust {rr.stderr.strip()[-200:]!r}")
            diffs += bool(rp.returncode) != bool(rr.returncode)
            continue
        a, b = json.loads(rp.stdout), json.loads(rr.stdout.strip().splitlines()[0])
        if step[0] == "map":
            name = a["name"]
        if a != b:
            print(f"[DIFF] {step}: reports differ\n  py {a}\n  rs {b}")
            diffs += 1
    sa, sb = snapshot(PY), snapshot(RS)
    if name:
        sa.update(new_level_files(PY, name))
        sb.update(new_level_files(RS, name))
    for rel in sorted(set(sa) | set(sb)):
        if rel not in sa or rel not in sb:
            print(f"[DIFF] {rel}: only in {'python' if rel in sa else 'rust'}")
            diffs += 1
        elif norm(rel, sa[rel]) != norm(rel, sb[rel]):
            print(f"[DIFF] {rel}: differs")
            diffs += 1
    print(f"{len(STEPS)} editor steps, {len(sa)} files written; {diffs} differences")
    for root in (PY, RS):
        clean(root, name)
    return 1 if diffs else 0


if __name__ == "__main__":
    raise SystemExit(main())
