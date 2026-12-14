"""Parity check for `dqxi text` / `dqxi npc-ie` (RP3b, developer tool). Python `tools/text_tool.py` and
`tools/npc_ie_edit.py` are the reference; every output goes to build/rp/text/{py,rs}, never game_assets/ or mod/.

    python tools/parity_text.py export [--only KEY ...]   bank JSON, index.json, text.csv, INDEX.md byte-equal
    python tools/parity_text.py edits [--limit N]         edited banks rebuilt by import: bytes + printed line
    python tools/parity_text.py save-mod [--bank KEY]     staged pack with pending structure + condition edits
    python tools/parity_text.py dump [--region N]         npc_ie_edit dump of every character of a region
    python tools/parity_text.py verify [--limit N]        both verifiers: same failures, same summary line

Pending conversation edits (build/npc_structure, build/npc_conditions) are written only for the save-mod case
and removed again afterwards (both tools read them from the project's build/ folder).
"""
from __future__ import annotations

import argparse
import io
import json
import shutil
import subprocess
import sys
import time
from contextlib import redirect_stdout
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from tools import npc_ie_edit  # noqa: E402
from tools import text_tool as T  # noqa: E402

RP = ROOT / "build" / "rp" / "text"
DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"


def rust(*args: str) -> tuple[subprocess.CompletedProcess, float]:
    t = time.perf_counter()
    r = subprocess.run([str(DQXI), "--root", str(ROOT), *args], capture_output=True, text=True, encoding="utf-8")
    return r, time.perf_counter() - t


def compare_trees(a: Path, b: Path) -> int:
    fa = {p.relative_to(a).as_posix(): p for p in a.rglob("*") if p.is_file()}
    fb = {p.relative_to(b).as_posix(): p for p in b.rglob("*") if p.is_file()}
    diffs = 0
    for k in sorted(set(fa) | set(fb)):
        if k not in fa or k not in fb:
            print(f"  only in {'py' if k in fa else 'rs'}: {k}")
            diffs += 1
        elif fa[k].read_bytes() != fb[k].read_bytes():
            print(f"  differs: {k}")
            diffs += 1
    print(f"{len(fa)} / {len(fb)} files, {diffs} difference(s)")
    return diffs


def cmd_export(a) -> int:
    py, rs = RP / "py" / "text", RP / "rs" / "text"
    for d in (py, rs):
        if d.exists():
            shutil.rmtree(d)
    saved = T.TEXT_DIR, T.BANKS_DIR
    T.TEXT_DIR, T.BANKS_DIR = py, py / "banks"
    out = io.StringIO()
    t = time.perf_counter()
    try:
        with redirect_stdout(out):
            T.cmd_export(argparse.Namespace(only=a.only, no_csv=False))
    finally:
        T.TEXT_DIR, T.BANKS_DIR = saved
    t_py = time.perf_counter() - t
    args = ["text", "export", "--out", str(rs)]
    for k in a.only or []:
        args += ["--only", k]
    r, t_rs = rust(*args)
    if r.returncode:
        print(r.stderr)
        return 1
    py_lines = out.getvalue().splitlines()
    rs_lines = r.stdout.splitlines()
    # the summary names the output folder; Python writes game_assets\text, the run here build\rp\text\...
    strip = lambda ls: [l.split(" to ")[0] + (" (" + l.split(" (", 1)[1] if " (" in l else "") for l in ls]
    lines_ok = strip(py_lines) == strip(rs_lines)
    print("printed lines equal" if lines_ok else f"printed lines differ:\n  py {py_lines}\n  rs {rs_lines}")
    diffs = compare_trees(py, rs) + (not lines_ok)
    print(f"python {t_py:.1f} s, rust {t_rs:.1f} s")
    return 1 if diffs else 0


def edited(bank: T.Bank, salt: int) -> dict:
    """A deterministic edit of every 3rd string: longer, shorter, emptied, tags added, duplicated text."""
    doc = bank.as_json()
    for i, e in enumerate(doc["entries"]):
        k = (i + salt) % 12
        if k == 0:
            e["text"] = e["text"] + "（追加）{CR}\nmore text {PLAYER}"
        elif k == 3:
            e["text"] = e["text"][: len(e["text"]) // 2]
        elif k == 6:
            e["text"] = "{ruby:使|つか}う {ITEM} x" * (1 + i % 5)
        elif k == 9:
            e["text"] = "same replacement text for many strings, long enough to move"
    return doc


def cmd_edits(a) -> int:
    banks = T.all_banks()
    step = max(1, len(banks) // a.limit) if a.limit else 1
    chosen = banks[::step][: a.limit or None]
    d = RP / "edits"
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    diffs = 0
    t_py = t_rs = 0.0
    for n, bank in enumerate(chosen):
        bank.load()
        doc = edited(bank, n)
        src = d / f"{n:04d}.json"
        src.write_text(json.dumps(doc, ensure_ascii=False), encoding="utf-8")
        po, ro = d / f"{n:04d}.py.bxon", d / f"{n:04d}.rs.bxon"
        out = io.StringIO()
        t = time.perf_counter()
        try:
            with redirect_stdout(out):
                T.cmd_import(argparse.Namespace(bank=bank.key, json=src, out=po))
            py_line, py_err = out.getvalue().strip(), None
        except (ValueError, SystemExit) as exc:
            py_line, py_err = None, str(exc)
        t_py += time.perf_counter() - t
        r, dt = rust("text", "import", "--bank", bank.key, "--json", str(src), "--out", str(ro))
        t_rs += dt
        if py_err is not None:
            if r.returncode == 0 or r.stderr.strip().splitlines()[0] != py_err:
                print(f"  {bank.key}: python refused ({py_err}), rust: {r.stderr.strip() or 'accepted'}")
                diffs += 1
            continue
        if r.returncode:
            print(f"  {bank.key}: rust failed: {r.stderr.strip()}")
            diffs += 1
            continue
        if po.read_bytes() != ro.read_bytes() or py_line.replace(str(po), "OUT") != r.stdout.strip().replace(str(ro), "OUT"):
            print(f"  {bank.key}: differs\n    py {py_line}\n    rs {r.stdout.strip()}")
            diffs += 1
    print(f"{len(chosen)} edited banks, {diffs} difference(s); python {t_py:.1f} s, rust {t_rs:.1f} s")
    return 1 if diffs else 0


def cmd_save_mod(a) -> int:
    key = a.bank
    bank = T.import_bank(key)
    doc = edited(bank, 1)
    original = {e.offset: e.text for e in bank.entries}
    for e in doc["entries"]:
        if e["location"].startswith("text@"):  # nothing re-points these, a grown one is refused (as it should be)
            e["text"] = original[e["offset"]]
    d = RP / "savemod"
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    src = d / "bank.json"
    src.write_text(json.dumps(doc, ensure_ascii=False), encoding="utf-8")
    # pending edits: rebuild two characters' talk trees (one with an extra line), conditions on two others
    count = T.u32(bank.data, 0x20)
    with_talks = [c for c in range(count) if npc_ie_edit.dump_char(bank.data, c)["talks"]]
    structure = {}
    for c in with_talks[:2]:
        m = npc_ie_edit.dump_char(bank.data, c)
        m["talks"][0]["variants"][0]["lines"].append({"speaker": "テスト", "text": "new line {PLAYER}", "kind": 0})
        structure[str(c)] = m
    conditions = [{"char": c, "talk": 0, "group": 3, "min": 1, "time": 7, "first": 1} for c in with_talks[2:4]]
    conditions.append({"char": with_talks[0], "talk": 0, "group": 9, "min": 9, "time": 9})  # superseded by the structure
    sfile = npc_ie_edit.STRUCTURE_DIR / (key.replace("/", "_") + ".json")
    cfile = T.CONDITION_DIR / (key.replace("/", "_") + ".json")
    for f in (sfile, cfile):
        if f.exists():
            print(f"{f} exists; not overwriting pending edits")
            return 1
    made = [p for p in (sfile.parent, cfile.parent) if not p.exists()]
    sfile.parent.mkdir(parents=True, exist_ok=True)
    cfile.parent.mkdir(parents=True, exist_ok=True)
    sfile.write_text(json.dumps(structure, ensure_ascii=False), encoding="utf-8")
    cfile.write_text(json.dumps(conditions), encoding="utf-8")
    try:
        saved = T.MOD_DIR
        T.MOD_DIR = d / "py_mod"
        out = io.StringIO()
        t = time.perf_counter()
        try:
            with redirect_stdout(out):
                T.cmd_save_mod(argparse.Namespace(bank=key, json=src))
        finally:
            T.MOD_DIR = saved
        t_py = time.perf_counter() - t
        r, t_rs = rust("text", "save-mod", "--bank", key, "--json", str(src), "--mod", str(d / "rs_mod"))
    finally:
        sfile.unlink()
        cfile.unlink()
        for p in made:
            p.rmdir()
    if r.returncode:
        print(r.stderr)
        return 1
    norm = lambda s, m: s.replace(str((d / m).relative_to(ROOT)), "MOD").strip().splitlines()
    py_lines, rs_lines = norm(out.getvalue(), "py_mod"), norm(r.stdout, "rs_mod")
    ok = py_lines == rs_lines
    print("printed lines equal" if ok else f"printed lines differ:\n  py {py_lines}\n  rs {rs_lines}")
    for l in py_lines:
        print("   ", l)
    diffs = compare_trees(d / "py_mod", d / "rs_mod") + (not ok)
    print(f"python {t_py:.2f} s, rust {t_rs:.2f} s")
    return 1 if diffs else 0


def cmd_dump(a) -> int:
    data = npc_ie_edit.bank_path(a.region).read_bytes()
    count = T.u32(data, 0x20)
    diffs = 0
    for c in range(0, count, a.step):
        py = json.dumps(npc_ie_edit.dump_char(data, c), ensure_ascii=False)
        r, _ = rust("npc-ie", "dump", "--region", str(a.region), "--char", str(c))
        if r.stdout.strip() != py:
            print(f"  char {c} differs")
            diffs += 1
    print(f"region {a.region}: {len(range(0, count, a.step))} characters, {diffs} difference(s)")
    return 1 if diffs else 0


def cmd_verify(a) -> int:
    out = io.StringIO()
    t = time.perf_counter()
    with redirect_stdout(out):
        code = T.cmd_verify(argparse.Namespace(bank=None, limit=a.limit))
    t_py = time.perf_counter() - t
    args = ["text", "verify"] + (["--limit", str(a.limit)] if a.limit else [])
    r, t_rs = rust(*args)
    same = out.getvalue().strip() == r.stdout.strip() and code == r.returncode
    print(out.getvalue().strip().splitlines()[-1])
    print("same output and exit code" if same else f"differs:\n--- py\n{out.getvalue()}\n--- rs\n{r.stdout}{r.stderr}")
    print(f"python {t_py:.1f} s, rust {t_rs:.1f} s")
    return 0 if same else 1


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    e = sub.add_parser("export")
    e.add_argument("--only", action="append")
    ed = sub.add_parser("edits")
    ed.add_argument("--limit", type=int, default=0)
    s = sub.add_parser("save-mod")
    s.add_argument("--bank", default="param/region/r001/npc_ie")
    du = sub.add_parser("dump")
    du.add_argument("--region", type=int, default=1)
    du.add_argument("--step", type=int, default=1)
    v = sub.add_parser("verify")
    v.add_argument("--limit", type=int, default=0)
    a = ap.parse_args()
    return {"export": cmd_export, "edits": cmd_edits, "save-mod": cmd_save_mod, "dump": cmd_dump, "verify": cmd_verify}[a.cmd](a)


if __name__ == "__main__":
    raise SystemExit(main())
