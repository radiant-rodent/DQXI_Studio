"""Rust-port parity harness (developer tool, docs/RUST_PORT_PLAN.md).

Runs a Python tool and the matching `dqxi` subcommand on the full game, each in its own sandbox
project folder, then compares every output file:

* game formats and other binaries: byte-identical
* .json: byte-identical, else parsed-equal (ignoring volatile keys such as ``generated_at``)
* .png: same size, same text chunks, same decoded RGBA
* .md/.txt/.sha256/.jsonl: byte-identical

    python tools/parity.py extract                 # extract-rom + extract-game-data + extract-arcs
    python tools/parity.py extract --only arcs     # one step (needs the earlier ones in the sandboxes)
    python tools/parity.py extract --compare-only  # re-compare existing sandboxes

Sandboxes: build/rp/py and build/rp/rs (each has a copy of tools/ so the Python tools write
there). The report goes to build/rp/<suite>_report.json; the exit code is 0 only with no
differences.
"""
from __future__ import annotations

import argparse
import filecmp
import json
import os
import shutil
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

try:
    from tools import local_paths as _lp
except ImportError:  # run as tools/parity.py
    import local_paths as _lp

REPO = _lp.REPO
RP = REPO / "build" / "rp"
PY_ROOT = RP / "py"
RS_ROOT = RP / "rs"
DQXI = REPO / "viewer_rs" / "target" / "release" / ("dqxi.exe" if os.name == "nt" else "dqxi")
VOLATILE_KEYS = {"generated_at", "elapsed_seconds"}

# suite -> steps: (id, python argv (run in PY_ROOT), dqxi argv, output paths to compare)
SUITES = {
    "extract": [
        ("rom", ["tools/extract_rom.py", "--rom", "{rom}", "--out", "{root}/original"],
         ["extract-rom", "--rom", "{rom}", "--out", "{root}/original"], ["original"]),
        ("game-data", ["tools/extract_game_data.py", "--all"], ["extract-game-data", "--all"], ["game_data/romfs", "game_data/packs",
                                                                                                "game_data/manifest.json",
                                                                                                "game_data/README.md"]),
        ("arcs", ["tools/extract_arcs.py"], ["extract-arcs"], ["game_data/arcs"]),
    ],
    # convert suites need game_data/ in both sandboxes (run the extract suite first)
    "textures": [
        ("textures", ["tools/convert_assets.py", "--textures"], ["convert", "--textures"],
         ["game_assets/textures", "game_assets/textures_manifest.jsonl", "game_assets/textures_summary.json",
          "game_assets/conversion_run.json"]),
    ],
    "layouts": [
        ("layouts", ["tools/convert_assets.py", "--layouts"], ["convert", "--layouts"],
         ["game_assets/layouts", "game_assets/layouts_manifest.jsonl", "game_assets/layouts_summary.json",
          "game_assets/conversion_run.json"]),
    ],
    "tables": [
        ("tables", ["tools/convert_assets.py", "--tables"], ["convert", "--tables"],
         ["game_assets/tables", "game_assets/tables_manifest.jsonl", "game_assets/tables_summary.json",
          "game_assets/conversion_run.json"]),
    ],
    "audio": [
        ("audio", ["tools/convert_assets.py", "--audio"], ["convert", "--audio"],
         ["game_assets/audio", "game_assets/audio_manifest.jsonl", "game_assets/audio_summary.json",
          "game_assets/conversion_run.json"]),
    ],
    "scripts": [
        ("scripts", ["tools/convert_assets.py", "--scripts"], ["convert", "--scripts"],
         ["game_assets/scripts", "game_assets/scripts_manifest.jsonl", "game_assets/scripts_summary.json",
          "game_assets/conversion_run.json"]),
    ],
    "models": [
        ("models", ["tools/convert_assets.py", "--models"], ["convert", "--models"],
         ["game_assets/models", "game_assets/models_manifest.jsonl", "game_assets/models_summary.json",
          "game_assets/conversion_run.json"]),
    ],
    "decompile": [
        ("decompile", ["tools/squirrel_decompile.py", "--all", "--workers", "8"], ["decompile-scripts", "--all"],
         ["game_assets/scripts", "audit/SCRIPT_DECOMPILE.json", "audit/SCRIPT_DECOMPILE.md"]),
    ],
    "maps": [
        ("maps", ["tools/map_tool.py", "export", "--all"], ["maps-export", "--all"], ["game_assets/maps"]),
    ],
    "catalogs": [
        ("names", ["tools/build_model_names.py"], ["model-names"],
         ["game_assets/models/model_names.json", "game_assets/maps/area_names.json"]),
        ("audio", ["tools/audio_catalog.py"], ["audio-catalog"],
         ["game_assets/audio/ost.json", "game_assets/audio/AUDIO_CATALOG.md"]),
        ("fonts", ["tools/font_tool.py", "export"], ["fonts-export"], ["game_assets/fonts"]),
    ],
    "asm": [
        ("asm", ["tools/disasm.py"], ["disasm"], ["asm"]),
    ],
    # editor indexes (RP3a); `catalog` reads the retail table, `catalog-edit` an edited one (build/rp/item_edit.bxon)
    "indexes": [
        ("catalog", ["tools/item_catalog.py", "--table", "game_data/packs/syscmn/item.bxon"],
         ["item-catalog", "--table", "game_data/packs/syscmn/item.bxon"],
         ["game_assets/maps/item_catalog.json", "game_assets/maps/item_names.json"]),
        ("catalog-edit", ["tools/item_catalog.py", "--table", str(REPO / "build/rp/item_edit.bxon")],
         ["item-catalog", "--table", str(REPO / "build/rp/item_edit.bxon")],
         ["game_assets/maps/item_catalog.json", "game_assets/maps/item_names.json"]),
        ("droprows", ["tools/drop_row_users.py"], ["drop-row-users"], ["game_assets/maps/drop_row_users.json"]),
        ("slots", ["tools/slot_info.py"], ["slot-info"], ["game_assets/maps/slot_info.json"]),
    ],
}

# inputs a suite reads besides game_data/ (copied from the real project into both sandboxes, the
# suite's output folder cleared first)
SEEDS = {
    "models": ("game_assets/models", ["game_assets/models/material_map.json.gz", "game_assets/models/skin_map.json.gz"]),
    # None: nothing is cleared (the maps folder holds the scenes the indexes read)
    "indexes": (None, [f"game_assets/maps/{n}.json" for n in ("item_catalog", "item_names", "item_catalog.retail",
                                                              "item_names.retail", "script_links")]
                + ["editor_projects/level_map_overrides.json"]),
}


def prepare_sandbox(root: Path) -> None:
    (root / "viewer_rs").mkdir(parents=True, exist_ok=True)  # repo marker for `dqxi`
    dst = root / "tools"
    if dst.exists():
        shutil.rmtree(dst)
    shutil.copytree(REPO / "tools", dst, ignore=shutil.ignore_patterns("__pycache__", "bin", "obj", "*.exe"))


def fill(argv: list[str], root: Path, rom: Path) -> list[str]:
    return [a.replace("{root}", str(root)).replace("{rom}", str(rom)) for a in argv]


def run_step(cmd: list[str], cwd: Path, env: dict, log: Path) -> tuple[int, float]:
    t = time.time()
    with open(log, "w", encoding="utf-8") as f:
        code = subprocess.run(cmd, cwd=cwd, env=env, stdout=f, stderr=subprocess.STDOUT).returncode
    return code, time.time() - t


def strip_volatile(v):
    if isinstance(v, dict):
        return {k: strip_volatile(x) for k, x in v.items() if k not in VOLATILE_KEYS}
    if isinstance(v, list):
        return [strip_volatile(x) for x in v]
    return v


def compare_png(a: Path, b: Path) -> str | None:
    from PIL import Image
    with Image.open(a) as ia, Image.open(b) as ib:
        if ia.size != ib.size:
            return f"png size {ia.size} vs {ib.size}"
        if dict(ia.text) != dict(ib.text):
            return f"png text {dict(ia.text)} vs {dict(ib.text)}"
        if ia.convert("RGBA").tobytes() != ib.convert("RGBA").tobytes():
            return "png pixels differ"
    return None


def compare_file(a: Path, b: Path) -> str | None:
    """None when equal by the parity rules, else a short reason."""
    if a.stat().st_size == b.stat().st_size and filecmp.cmp(a, b, shallow=False):
        return None
    if a.suffix.lower() == ".png":
        return compare_png(a, b)
    if a.suffix.lower() == ".json":
        try:
            ja = json.loads(a.read_text(encoding="utf-8"))
            jb = json.loads(b.read_text(encoding="utf-8"))
        except ValueError as exc:
            return f"json parse: {exc}"
        if strip_volatile(ja) == strip_volatile(jb):
            return None
        return "json differs"
    return f"bytes differ ({a.stat().st_size} vs {b.stat().st_size})"


def list_files(base: Path) -> dict[str, Path]:
    if base.is_file():
        return {"": base}
    out = {}
    for dirpath, _dirs, files in os.walk(base):
        for name in files:
            p = Path(dirpath) / name
            out[p.relative_to(base).as_posix()] = p
    return out


def compare(paths: list[str], workers: int) -> dict:
    report = {"compared": 0, "equal": 0, "missing_in_rust": [], "extra_in_rust": [], "different": []}
    jobs = []
    for rel in paths:
        a_files = list_files(PY_ROOT / rel) if (PY_ROOT / rel).exists() else {}
        b_files = list_files(RS_ROOT / rel) if (RS_ROOT / rel).exists() else {}
        for k in sorted(a_files.keys() - b_files.keys()):
            report["missing_in_rust"].append(f"{rel}/{k}".rstrip("/"))
        for k in sorted(b_files.keys() - a_files.keys()):
            report["extra_in_rust"].append(f"{rel}/{k}".rstrip("/"))
        for k in sorted(a_files.keys() & b_files.keys()):
            jobs.append((f"{rel}/{k}".rstrip("/"), a_files[k], b_files[k]))
    with ThreadPoolExecutor(max_workers=workers) as pool:
        for (name, _a, _b), why in zip(jobs, pool.map(lambda j: compare_file(j[1], j[2]), jobs)):
            report["compared"] += 1
            if why is None:
                report["equal"] += 1
            else:
                report["different"].append({"file": name, "why": why})
    return report


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("suite", choices=sorted(SUITES))
    ap.add_argument("--only", help="comma-separated step ids")
    ap.add_argument("--compare-only", action="store_true")
    ap.add_argument("--rust-only", action="store_true", help="keep the Python sandbox's outputs, rerun only dqxi")
    ap.add_argument("--workers", type=int, default=8)
    a = ap.parse_args(argv)

    steps = [s for s in SUITES[a.suite] if not a.only or s[0] in a.only.split(",")]
    rom = _lp.rom()
    env = dict(os.environ, PYTHONIOENCODING="utf-8", DQXI_ROM=str(rom), DQXI_TRANSLATE_ROOT=str(_lp.translate()))
    timings = {}
    if not a.compare_only:
        if not DQXI.is_file():
            print(f"build the Rust tools first: cargo build --release -p dqxi_cli (in viewer_rs/); missing {DQXI}")
            return 2
        for root in ((RS_ROOT,) if a.rust_only else (PY_ROOT, RS_ROOT)):
            prepare_sandbox(root)
            if a.suite in SEEDS:
                out_dir, seeds = SEEDS[a.suite]
                if out_dir and (root / out_dir).exists():
                    shutil.rmtree(root / out_dir)
                for rel in seeds:
                    if (REPO / rel).is_file():
                        (root / rel).parent.mkdir(parents=True, exist_ok=True)
                        shutil.copy2(REPO / rel, root / rel)
        for sid, py_argv, rs_argv, _paths in steps:
            print(f"== {sid}: python ...", flush=True)
            if a.rust_only:
                code_py, t_py = 0, 0.0
            else:
                code_py, t_py = run_step([sys.executable, *fill(py_argv, PY_ROOT, rom)], PY_ROOT, env, RP / f"{sid}.py.log")
            print(f"   python exit {code_py} in {t_py:.1f}s; rust ...", flush=True)
            code_rs, t_rs = run_step([str(DQXI), "--root", str(RS_ROOT), "--workers", str(a.workers), *fill(rs_argv, RS_ROOT, rom)],
                                     RS_ROOT, env, RP / f"{sid}.rs.log")
            print(f"   rust exit {code_rs} in {t_rs:.1f}s", flush=True)
            timings[sid] = {"python_s": round(t_py, 1), "rust_s": round(t_rs, 1), "python_exit": code_py, "rust_exit": code_rs}
            if code_py or code_rs:
                print(f"   step failed; see {RP}/{sid}.*.log")
                return 1
    paths = [p for s in steps for p in s[3]]
    print("comparing ...", flush=True)
    t = time.time()
    report = compare(paths, a.workers)
    report["timings"] = timings
    report["compare_s"] = round(time.time() - t, 1)
    out = RP / f"{a.suite}_report.json"
    out.write_text(json.dumps(report, indent=2), encoding="utf-8")
    bad = len(report["different"]) + len(report["missing_in_rust"]) + len(report["extra_in_rust"])
    print(f"{report['equal']:,} / {report['compared']:,} files equal; {len(report['different'])} different, "
          f"{len(report['missing_in_rust'])} missing in Rust, {len(report['extra_in_rust'])} extra in Rust -> {out}")
    for d in report["different"][:15]:
        print(f"  DIFF {d['file']}: {d['why']}")
    for m in report["missing_in_rust"][:5]:
        print(f"  MISSING {m}")
    for m in report["extra_in_rust"][:5]:
        print(f"  EXTRA {m}")
    for sid, t in timings.items():
        print(f"  {sid}: python {t['python_s']}s, rust {t['rust_s']}s")
    return 0 if bad == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
