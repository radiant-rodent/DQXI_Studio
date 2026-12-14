"""Parity check for RP3c (developer tool): Rust layout / texture writers and the texture + layout families of
asset_replace against the Python reference. Output goes to build/rp/lt, never game_assets/ or mod/.

    python tools/parity_layout_texture.py textures [--etc1-pixels N] [--limit N]
    python tools/parity_layout_texture.py layouts [--limit N]
    python tools/parity_layout_texture.py add-pane [--limit N]
    python tools/parity_layout_texture.py replace

textures: every BFLIM with an exported PNG, encoded from that PNG (and from a noise picture of the same size for the
uncompressed formats) by texture_tool.png_to_bflim and `dqxi texture rebuild --batch`. Python's ETC1 encoder is pure
Python (~1.5 ms per 4x4 block, ~3 h for the game), so ETC1 / ETC1A4 run on the smallest textures up to
--etc1-pixels per format (default 1.5 M); Rust still encodes every ETC1 texture (errors / sizes checked).
layouts: every layout JSON with deterministic pane edits (transform, size, shorter / same / longer text).
"""
from __future__ import annotations

import argparse
import contextlib
import copy
import io
import json
import shutil
import struct
import subprocess
import sys
import time
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from tools import asset_replace, layout_tool, texture_tool  # noqa: E402

RP = ROOT / "build" / "rp" / "lt"
DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"


def rust(*args: str) -> tuple[subprocess.CompletedProcess, float]:
    t = time.perf_counter()
    r = subprocess.run([str(DQXI), "--root", str(ROOT), *args], capture_output=True, text=True, encoding="utf-8")
    return r, time.perf_counter() - t


def fresh(d: Path) -> Path:
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    return d


def cmd_textures(a) -> int:
    d = fresh(RP / "tex")
    arcs = ROOT / "game_data" / "arcs"
    cases = []  # (name, png, orig)
    etc = {10: [], 11: []}
    for b in sorted(arcs.rglob("*.bflim")):
        png = ROOT / "game_assets" / "textures" / b.relative_to(ROOT / "game_data").with_suffix(".png")
        if not png.is_file():
            continue
        f = b.read_bytes()[-0x28:]
        w, h, _al, fmt, _fl = struct.unpack_from("<HHHBB", f, 0x1C)
        if fmt in etc:
            etc[fmt].append((w * h, b, png))
        else:
            cases.append((f"r{len(cases):05d}", png, b))
    noise = d / "noise"
    noise.mkdir()
    rng = np.random.RandomState(7)
    for name, png, b in list(cases):
        with Image.open(png) as im:
            size = im.size
        n = noise / f"{name}.png"
        Image.fromarray(rng.randint(0, 256, (size[1], size[0], 4)).astype(np.uint8), "RGBA").save(n)
        cases.append((f"n{name[1:]}", n, b))
    all_etc = []
    for fmt, items in etc.items():
        items.sort(key=lambda x: (x[0], str(x[1])))
        budget = 0
        for px, b, png in items:
            all_etc.append((f"e{len(all_etc):05d}", png, b))
            if budget + px <= a.etc1_pixels:
                budget += px
                cases.append((f"e{len(all_etc) - 1:05d}", png, b))
    if a.limit:
        cases = cases[: a.limit]
    print(f"{len(cases)} encodes compared ({sum(1 for c in cases if c[0][0] == 'e')} ETC1/ETC1A4), "
          f"{len(all_etc)} ETC1 textures encoded by Rust alone")
    # python
    t = time.perf_counter()
    py_out = {}
    for name, png, b in cases:
        try:
            py_out[name] = texture_tool.png_to_bflim(png, b.read_bytes())
        except Exception as exc:  # noqa: BLE001
            py_out[name] = f"error {type(exc).__name__}: {exc}"
    t_py = time.perf_counter() - t
    # rust
    lst = d / "batch.txt"
    lst.write_text("".join(f"{png}\t{b}\t{d / (name + '.rs.bflim')}\n" for name, png, b in cases), encoding="utf-8")
    r, t_rs = rust("texture", "rebuild", "--batch", str(lst))
    lines = r.stdout.splitlines()
    diffs = 0
    for (name, png, b), line in zip(cases, lines):
        p = py_out[name]
        if isinstance(p, str):
            if not line.startswith("error"):
                print(f"  {name} {png.name}: python {p}, rust {line}")
                diffs += 1
        elif not line.startswith("ok") or (d / f"{name}.rs.bflim").read_bytes() != p:
            print(f"  {name} {png.relative_to(ROOT)}: differs ({line})")
            diffs += 1
    if len(lines) != len(cases):
        print(f"rust printed {len(lines)} lines for {len(cases)} cases: {r.stderr[-500:]}")
        diffs += 1
    print(f"{len(cases) - diffs} / {len(cases)} equal; python {t_py:.1f} s, rust {t_rs:.1f} s")
    # rust alone: every ETC1 texture
    lst2 = d / "etc_all.txt"
    lst2.write_text("".join(f"{png}\t{b}\t{d / (name + '.etc.bflim')}\n" for name, png, b in all_etc), encoding="utf-8")
    r2, t2 = rust("texture", "rebuild", "--batch", str(lst2))
    bad = 0
    for (name, png, b), line in zip(all_etc, r2.stdout.splitlines()):
        if not line.startswith("ok") or int(line.split()[1]) != b.stat().st_size:
            bad += 1
    print(f"rust ETC1 sweep: {len(all_etc)} textures, {bad} errors or size changes (mip-mapped files shrink by design), {t2:.1f} s")
    return 1 if diffs else 0


def edit_layout(doc: dict, salt: int) -> dict:
    doc = copy.deepcopy(doc)
    for i, p in enumerate(doc.get("panes", [])):
        k = (i + salt) % 5
        if k == 0:
            p["translate"] = [v + 1.5 for v in p["translate"]]
        elif k == 1:
            p["size"] = [p["size"][0] * 2, p["size"][1] / 3]
        elif k == 2:
            p["scale"] = [0.1, -2.25]
        if "text" in p:
            t = p["text"]
            p["text"] = [t[: len(t) // 2], t, t + " (longer text for the parity run)", "x" * 80][(i + salt) % 4]
    return doc


def cmd_layouts(a) -> int:
    d = fresh(RP / "lyt")
    files = sorted((ROOT / "game_assets" / "layouts" / "arcs").rglob("*.json"))
    if a.limit:
        files = files[: a.limit]
    jobs = []
    py = {}
    t_py = 0.0
    for n, f in enumerate(files):
        doc = edit_layout(json.loads(f.read_text(encoding="utf-8")), n)
        src = d / f"{n:05d}.json"
        src.write_text(json.dumps(doc, ensure_ascii=False), encoding="utf-8")
        t = time.perf_counter()
        try:
            if doc.get("format") == "BFLAN":
                py[n] = (layout_tool.build_bflan(doc), [])
            else:
                warnings = layout_tool.apply_pane_edits(copy.deepcopy(doc))
                py[n] = (layout_tool.build_bflyt(doc), warnings)
        except Exception as exc:  # noqa: BLE001
            py[n] = f"error {exc}"
        t_py += time.perf_counter() - t
        jobs.append((n, src, d / f"{n:05d}.rs.bin"))
    lst = d / "batch.txt"
    lst.write_text("".join(f"{s}\t{o}\n" for _, s, o in jobs), encoding="utf-8")
    r, t_rs = rust("layout", "rebuild", "--batch", str(lst))
    diffs = 0
    grown = refused = 0
    for (n, src, out), line in zip(jobs, r.stdout.splitlines()):
        p = py[n]
        if isinstance(p, str):
            refused += 1
            if line != p:
                print(f"  {files[n].name}: python {p}\n    rust {line}")
                diffs += 1
            continue
        b, w = p
        grown += bool(w)
        if not line.startswith("ok") or out.read_bytes() != b or json.loads(line.split(" ", 2)[2]) != w:
            print(f"  {files[n].relative_to(ROOT)}: differs ({line[:200]})")
            diffs += 1
    print(f"{len(jobs)} edited layouts ({grown} with grown text, {refused} refused): {len(jobs) - diffs} equal; "
          f"python {t_py:.1f} s, rust {t_rs:.1f} s (one process, parallel)")
    return 1 if diffs else 0


def cmd_add_pane(a) -> int:
    d = fresh(RP / "addpane")
    files = sorted((ROOT / "game_data" / "arcs").rglob("*.bflyt"))[:: max(1, a.step)][: a.limit]
    diffs = n = 0
    for i, f in enumerate(files):
        doc = layout_tool.parse_bflyt(f.read_bytes())
        if not doc["panes"]:
            continue
        src = doc["panes"][i % len(doc["panes"])]["name"]
        n += 1
        for ext in (".bflyt", ".json"):
            po, ro = d / f"{i}.py{ext}", d / f"{i}.rs{ext}"
            try:
                out = layout_tool.add_pane(doc, src, "ParityNew")
                if ext == ".json":
                    po.write_text(json.dumps(out, indent=2, ensure_ascii=False), encoding="utf-8")
                else:
                    po.write_bytes(layout_tool.build_bflyt(out))
                pe = None
            except ValueError as exc:
                pe = str(exc)
            r, _ = rust("layout", "add-pane", str(f), "--copy", src, "--name", "ParityNew", "--out", str(ro))
            if pe is not None:
                if r.returncode == 0 or r.stderr.strip().splitlines()[0] != pe:
                    print(f"  {f.name}: python {pe}, rust {r.stderr.strip()}")
                    diffs += 1
            elif r.returncode or po.read_bytes() != ro.read_bytes():
                print(f"  {f.name} {ext}: differs {r.stderr.strip()}")
                diffs += 1
    print(f"add-pane: {n} layouts x (bflyt, json): {diffs} difference(s)")
    return 1 if diffs else 0


def run_py(argv: list[str]) -> tuple[dict, str, str, int]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = asset_replace.main(argv)
    return json.loads(out.getvalue().strip().splitlines()[-1]), out.getvalue(), err.getvalue(), code


def cmd_replace(a) -> int:
    """build/asset_edits (the editor's scratch folder, both tools write there) is moved aside and put back after."""
    edits = ROOT / "build" / "asset_edits"
    saved = RP / "asset_edits_saved"
    if saved.exists():
        print(f"{saved} exists from an interrupted run; move it back to {edits} first")
        return 1
    saved.parent.mkdir(parents=True, exist_ok=True)
    if edits.exists():
        shutil.move(str(edits), str(saved))
    try:
        return _replace(edits)
    finally:
        if edits.exists():
            shutil.rmtree(edits)
        if saved.exists():
            shutil.move(str(saved), str(edits))


def _replace(edits: Path) -> int:
    d = fresh(RP / "replace")
    tex_assets, lyt_assets = [], []
    pngs = sorted((ROOT / "game_assets" / "textures" / "arcs").rglob("*.png"))
    by_fmt = {}
    for p in pngs:
        if p.name.endswith(".preview.png"):
            continue
        b = ROOT / "game_data" / p.relative_to(ROOT / "game_assets" / "textures").with_suffix(".bflim")
        if not b.is_file():
            continue
        fmt = b.read_bytes()[-0x28 + 0x22]
        by_fmt.setdefault(fmt, []).append((b.stat().st_size, p))
    for fmt, items in sorted(by_fmt.items()):
        for _, p in sorted(items)[:2]:
            tex_assets.append(p.relative_to(ROOT / "game_assets" / "textures").as_posix())
    jsons = sorted((ROOT / "game_assets" / "layouts" / "arcs").rglob("*.json"))
    lyt_assets = [j.relative_to(ROOT / "game_assets" / "layouts").as_posix() for j in jsons[:: max(1, len(jsons) // 12)]]
    cases = []
    for t in tex_assets:
        png = ROOT / "game_assets" / "textures" / t
        cases.append(("texture", t, png, []))
    # a resized picture (refused, then accepted with --allow-resize) and a noise picture
    t0 = tex_assets[0]
    with Image.open(ROOT / "game_assets" / "textures" / t0) as im:
        w, h = im.size
    big = d / "bigger.png"
    Image.fromarray(np.full((h * 2, w * 2, 4), 200, np.uint8), "RGBA").save(big)
    cases.append(("texture", t0, big, []))
    cases.append(("texture", t0, big, ["--allow-resize"]))
    for j in lyt_assets:
        doc = edit_layout(json.loads((ROOT / "game_assets" / "layouts" / j).read_text(encoding="utf-8")), 3)
        e = d / (Path(j).name.replace(".json", "") + ".edited.json")
        e.write_text(json.dumps(doc, ensure_ascii=False), encoding="utf-8")
        cases.append(("layout", j, e, []))
        if doc.get("format") == "BFLYT":
            trimmed = {"format": "BFLYT", "panes": [{"name": p["name"], "translate": p["translate"]} for p in doc["panes"]]}
            tf = d / (Path(j).name.replace(".json", "") + ".trimmed.json")
            tf.write_text(json.dumps(trimmed), encoding="utf-8")
            cases.append(("layout", j, tf, []))
    diffs = 0
    t_py = t_rs = 0.0
    for k, (fam, asset, f, extra) in enumerate(cases):
        for action in ("inspect", "export", "replace"):
            if action != "replace" and (extra or k and cases[k - 1][1] == asset):
                continue
            base = [action, "--family", fam, "--asset", asset, "--json"]
            if action == "export":
                base += ["--out", "OUT"]
            if action == "replace":
                base += ["--file", str(f), "--stage", "--preview", "--mod", "MOD"] + extra
            results = {}
            for side in ("py", "rs"):
                argv = [x.replace("OUT", str(d / f"{side}_out")).replace("MOD", str(d / f"{side}_mod")) for x in base]
                if edits.exists():
                    shutil.rmtree(edits)
                t = time.perf_counter()
                if side == "py":
                    res, out, err, code = run_py(argv)
                    t_py += time.perf_counter() - t
                else:
                    r, dt = rust("asset-replace", *argv)
                    t_rs += dt
                    out, code = r.stdout, r.returncode
                    err = "".join(l for l in r.stderr.splitlines(True) if not l.startswith("[dqxi "))
                    res = json.loads(out.strip().splitlines()[-1])
                snap = {}
                if edits.exists():
                    for p in edits.rglob("*"):
                        if p.is_file():
                            data = p.read_bytes()
                            if p.suffix == ".png":
                                with Image.open(p) as im:
                                    data = (im.size, np.asarray(im.convert("RGBA")).tobytes())
                            snap[p.relative_to(edits).as_posix()] = data
                results[side] = (res, out.replace(f"{side}_mod", "MOD").replace(f"{side}_out", "OUT"),
                                 err, code, snap)
            (rp, op, ep, cp, sp), (rr, orr, er, cr, sr) = results["py"], results["rs"]
            norm = lambda x: json.loads(json.dumps(x).replace("py_mod", "MOD").replace("rs_mod", "MOD").replace("py_out", "OUT").replace("rs_out", "OUT"))
            problems = []
            if norm(rp) != norm(rr):
                problems.append(f"result\n      py {rp}\n      rs {rr}")
            if op.splitlines()[:-1] != orr.splitlines()[:-1] or ep.strip() != er.strip() or cp != cr:
                problems.append(f"printed / exit code\n      py {op[:300]!r} {ep[:300]!r} {cp}\n      rs {orr[:300]!r} {er[:300]!r} {cr}")
            if sp != sr:
                problems.append(f"build/asset_edits files differ: {sorted(set(sp) ^ set(sr)) or [k for k in sp if sp[k] != sr.get(k)]}")
            if action == "replace" and rp.get("staged"):
                a_, b_ = Path(rp["staged"]["mod_file"]), Path(rr["staged"]["mod_file"])
                if a_.read_bytes() != b_.read_bytes():
                    problems.append("staged pack differs")
            if action == "export" and rp.get("exported"):
                if (ROOT / rp["exported"]).read_bytes() != (ROOT / rr["exported"]).read_bytes():
                    problems.append("exported file differs")
            status = "ok" if rp.get("ok") else f"refused: {rp.get('error', '')[:80]}"
            if problems:
                diffs += 1
                print(f"  {action} {fam} {asset} {extra}: " + "; ".join(problems))
            elif action == "replace":
                print(f"  {action:7} {fam:7} {Path(asset).name} {' '.join(extra)}: equal ({status})")
    print(f"replace workflow: {len(cases)} cases, {diffs} difference(s); python {t_py:.1f} s, rust {t_rs:.1f} s")
    return 1 if diffs else 0


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    t = sub.add_parser("textures")
    t.add_argument("--etc1-pixels", type=int, default=1_500_000)
    t.add_argument("--limit", type=int, default=0)
    lo = sub.add_parser("layouts")
    lo.add_argument("--limit", type=int, default=0)
    ad = sub.add_parser("add-pane")
    ad.add_argument("--limit", type=int, default=150)
    ad.add_argument("--step", type=int, default=40)
    sub.add_parser("replace")
    a = ap.parse_args()
    return {"textures": cmd_textures, "layouts": cmd_layouts, "add-pane": cmd_add_pane, "replace": cmd_replace}[a.cmd](a)


if __name__ == "__main__":
    raise SystemExit(main())
