"""First-run setup: check prerequisites, remember where things are, build the editor's game data.

The Rust port `dqxi setup` (viewer_rs/crates/dqxi_cli/src/setup.rs, RP2z) does the same without Python
and is what DQXI Studio's setup wizard uses when `dqxi` is built; this script stays as the reference and
the fallback. It works the same from a terminal:

    python -m tools.setup_project check                 # what is missing (JSON on the @@status line)
    python -m tools.setup_project set-rom D:\\dumps\\DQXI.3ds
    python -m tools.setup_project set-toolkit D:\\src\\dq-xi-3ds-translation-tool
    python -m tools.setup_project get-toolkit           # git clone the public toolkit into third_party/
    python -m tools.setup_project install-packages      # pip install numpy pillow capstone
    python -m tools.setup_project run                   # extract + convert everything the editor reads

``run`` resumes: finished steps are recorded in ``build/setup_state.json`` and skipped next time
(``--redo`` starts over). Lines starting with ``@@`` are for the wizard:
``@@step <n> <total> <id> <label>``, ``@@done <id> <seconds>``, ``@@skip <id> <why>``,
``@@fail <id> <why>``, ``@@status <json>``. Everything else is the tools' own log output.

The ROM is only ever read. Nothing is downloaded except the toolkit clone and pip packages, and
only when asked for.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import shutil
import struct
import subprocess
import sys
import time
from pathlib import Path

try:
    from tools import local_paths as _lp
except ImportError:  # run as tools/setup_project.py
    import local_paths as _lp

REPO = _lp.REPO
STATE = REPO / "build" / "setup_state.json"
PACKAGES = {"numpy": "numpy", "PIL": "pillow", "capstone": "capstone"}
OPTIONAL_PACKAGES = {"keystone": "keystone-engine", "scipy": "scipy"}
TITLE_PRODUCT = b"CTR-P-BTZJ"
# SHA-256 of the reference dump's executable and exheader (also in backup/rom_hashes.sha256)
REFERENCE_HASHES = {
    "exefs/code.decompressed.bin": "dfcd1b7ad170eab3932abfaa702b694e6673dc0a8744bfc070765cc8c8cc24d8",
    "exheader.bin": "2e3524a5f34e1a809cf97576fab9da39ca0111c6d1af2bf45923b907896e5529",
}
NEEDED_FREE_GB = 25


# ---------------------------------------------------------------------------
# checks
# ---------------------------------------------------------------------------
def check_rom(path: Path) -> dict:
    """Cheap header check: a decrypted DQ XI cartridge image, without reading 4 GiB."""
    out = {"path": str(path), "ok": False, "problem": ""}
    if not str(path) or not path.is_file():
        out["problem"] = "No file chosen yet." if not str(path) or str(path) == "." else f"File not found: {path}"
        return out
    out["size"] = path.stat().st_size
    try:
        with open(path, "rb") as f:
            f.seek(0x100)
            if f.read(4) != b"NCSD":
                out["problem"] = ("This is not a 3DS cartridge image (.3ds/.cci). A .cia or a "
                                  "folder is not enough: dump the cartridge itself with GodMode9.")
                return out
            f.seek(0x120)
            offset, _size = struct.unpack("<II", f.read(8))
            ncch = offset * 0x200
            f.seek(ncch + 0x100)
            if f.read(4) != b"NCCH":
                out["problem"] = "The cartridge image has no readable game partition."
                return out
            f.seek(ncch + 0x150)
            product = f.read(16).rstrip(b"\0")
            f.seek(ncch + 0x188)
            flags = f.read(8)
    except OSError as err:
        out["problem"] = f"Cannot read the file: {err}"
        return out
    out["product"] = product.decode("ascii", "replace")
    if product != TITLE_PRODUCT:
        out["problem"] = (f"This is {out['product']}, not Dragon Quest XI (CTR-P-BTZJ, the Japanese "
                          "3DS release this project was built on).")
        return out
    if not flags[7] & 0x04:
        out["problem"] = ("The image is still encrypted. In GodMode9, select the file -> NCSD image options "
                          "-> Decrypt file (SD output), then choose the decrypted copy here.")
        return out
    out["ok"] = True
    return out


def git_available() -> bool:
    return shutil.which("git") is not None


def status() -> dict:
    missing = [mod for mod in PACKAGES if importlib.util.find_spec(mod) is None]
    optional_missing = [mod for mod in OPTIONAL_PACKAGES if importlib.util.find_spec(mod) is None]
    toolkit = _lp.translate()
    rom = _lp.rom()
    state = load_state()
    free = shutil.disk_usage(REPO).free
    have_data = (REPO / "game_data" / "romfs").is_dir() and (REPO / "game_assets" / "maps").is_dir()
    # the harness runs third_party/emutest/azahar/azahar.exe; `python -m tools.emu setup --source`
    # copies an Azahar install there once
    emu_ready = (REPO / "third_party" / "emutest" / "azahar" / "azahar.exe").is_file()
    emu_source = ""
    for cand in (toolkit / "_emutest" / "azahar", Path(r"C:\azahar"),
                 Path(os.environ.get("LOCALAPPDATA", "")) / "Programs" / "Azahar",
                 Path(os.environ.get("ProgramFiles", r"C:\Program Files")) / "Azahar"):
        if (cand / "azahar.exe").is_file():
            emu_source = str(cand)
            break
    return {
        "python": {"ok": sys.version_info >= (3, 10), "version": sys.version.split()[0],
                   "exe": sys.executable},
        "packages": {"ok": not missing, "missing": [PACKAGES[m] for m in missing],
                     "optional_missing": [OPTIONAL_PACKAGES[m] for m in optional_missing]},
        "toolkit": {"ok": _lp.is_toolkit(toolkit), "path": str(toolkit), "git": git_available(),
                    "clone_to": str(_lp.TRANSLATE_CLONE), "url": _lp.TRANSLATE_URL},
        "rom": check_rom(rom) if rom.is_file() else {"path": _lp.load().get("rom", ""), "ok": False,
                                                    "problem": "No game dump chosen yet."},
        "disk": {"free_gb": round(free / 2**30, 1), "ok": free / 2**30 >= NEEDED_FREE_GB or have_data,
                 "needed_gb": NEEDED_FREE_GB},
        "dotnet": shutil.which("dotnet") is not None,
        "emulator": {"ok": emu_ready, "source": emu_source},
        "data": {"ok": have_data and state.get("complete", have_data), "steps_done": sorted(state.get("done", {})),
                 "total_steps": len(STEPS)},
    }


# ---------------------------------------------------------------------------
# the data build
# ---------------------------------------------------------------------------
def load_state() -> dict:
    try:
        return json.loads(STATE.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def save_state(state: dict) -> None:
    STATE.parent.mkdir(parents=True, exist_ok=True)
    STATE.write_text(json.dumps(state, indent=2) + "\n", encoding="utf-8")


def py(*args: str) -> list[str]:
    return [sys.executable, *args]


def verify_hashes() -> str | None:
    for rel, want in REFERENCE_HASHES.items():
        p = REPO / "original" / rel
        if not p.is_file():
            return f"{rel} was not extracted"
        got = hashlib.sha256(p.read_bytes()).hexdigest()
        if got != want:
            return (f"{rel} differs from the reference dump: this is another revision of the game. "
                    "Names, offsets and patches in this project were made for the reference revision "
                    "and may not fit.")
    return None


def spica_maps() -> int:
    """Per-draw material / skin manifests: the Rust `dqxi model-maps` when built (same output as the .NET
    SpicaRef dump, docs/agents/RUST_PORT_PLAN.md), else SpicaRef; -1 when neither can run."""
    if DQXI.is_file():
        return subprocess.run([str(DQXI), "--root", str(REPO), "--workers", _workers(), "model-maps"], cwd=REPO).returncode
    if shutil.which("dotnet") is None:
        return -1
    exe = REPO / "tools/spica_ref/bin/Release/net9.0/SpicaRef.exe"
    if not exe.is_file():
        r = subprocess.run(["dotnet", "build", str(REPO / "tools/spica_ref"), "-c", "Release"], cwd=REPO)
        if r.returncode:
            return r.returncode
    import gzip
    paths = sorted(p.relative_to(REPO).as_posix() for p in (REPO / "game_data").rglob("*.bch"))
    (REPO / "build").mkdir(exist_ok=True)
    (REPO / "build/all_bch.txt").write_text("\n".join(paths) + "\n", encoding="utf-8")
    (REPO / "game_assets/models").mkdir(parents=True, exist_ok=True)
    for command, out, gz in (("materials", "build/material_map.json", "game_assets/models/material_map.json.gz"),
                             ("skin", "build/skin_map.json", "game_assets/models/skin_map.json.gz")):
        r = subprocess.run([str(exe), command, "build/all_bch.txt", out, "."], cwd=REPO)
        if r.returncode:
            return r.returncode
        with open(REPO / out, "rb") as src, gzip.open(REPO / gz, "wb", compresslevel=6) as dst:
            shutil.copyfileobj(src, dst, 1 << 20)
    return 0


def _workers() -> str:
    return str(max(2, min(8, (os.cpu_count() or 4) - 1)))


DQXI = REPO / "viewer_rs" / "target" / "release" / ("dqxi.exe" if os.name == "nt" else "dqxi")


def native_or_py(dqxi_args: list[str], py_args: list[str]) -> list[str]:
    """The Rust `dqxi` tool when it is built (parity-proven, docs/agents/RUST_PORT_PLAN.md), else Python."""
    if DQXI.is_file():
        return [str(DQXI), "--root", str(REPO), "--workers", _workers(), *dqxi_args]
    return py(*py_args)


# (id, label, minutes on a typical machine, needs, command or callable)
STEPS = [
    ("rom", "Unpack the cartridge", 2, None,
     lambda: native_or_py(["extract-rom", "--rom", str(_lp.rom()), "--out", str(REPO / "original")],
                          ["tools/extract_rom.py", "--rom", str(_lp.rom()), "--out", str(REPO / "original")])),
    ("hashes", "Check the game revision", 0, None, "verify_hashes"),
    ("romfs", "Extract the game files", 15, None,
     lambda: native_or_py(["extract-game-data", "--all"], ["tools/extract_game_data.py", "--all", "--workers", _workers()])),
    ("arcs", "Open the UI archives", 2, None,
     lambda: native_or_py(["extract-arcs"], ["tools/extract_arcs.py"])),
    ("spica", "Model material maps", 1, None, "spica_maps"),
    ("assets", "Convert textures, models, layouts, tables, audio", 30, None,
     lambda: native_or_py(["convert", "--all"], ["tools/convert_assets.py", "--all", "--workers", _workers()])),
    ("scripts", "Decompile the game scripts", 5, None,
     lambda: native_or_py(["decompile-scripts", "--all"], ["tools/squirrel_decompile.py", "--all", "--workers", _workers()])),
    ("script_index", "Script function index (Scripts view)", 1, None,
     lambda: native_or_py(["tool", "tools.script_build", "index"], ["tools/script_build.py", "index"])),
    ("maps", "Decode the level maps", 5, None,
     lambda: native_or_py(["maps-export", "--all"], ["tools/map_tool.py", "export", "--all"])),
    ("names", "In-game model and area names", 1, None, lambda: native_or_py(["model-names"], ["tools/build_model_names.py"])),
    ("faces", "Face expression catalogue", 1, None, lambda: native_or_py(["face-expressions"], ["tools/face_expressions.py", "scan"])),
    ("audio", "Audio catalogue", 1, None, lambda: native_or_py(["audio-catalog"], ["tools/audio_catalog.py"])),
    ("fonts", "Game font sheets", 1, None, lambda: native_or_py(["fonts-export"], ["tools/font_tool.py", "export"])),
    ("text", "Text banks for the dialogue editor", 1, None, lambda: native_or_py(["text", "export"], ["tools/text_tool.py", "export"])),
    ("talk", "What NPCs say (Level Editor talk list)", 1, None, lambda: native_or_py(["tool", "tools.npc_talk"], ["tools/npc_talk.py"])),
    ("asm", "Disassemble the game code", 5, None, lambda: native_or_py(["disasm"], ["tools/disasm.py"])),
]


def run(redo: bool, only: list[str] | None) -> int:
    rom = _lp.rom()
    rom_check = check_rom(rom)
    if not rom_check["ok"]:
        print(f"@@fail rom {rom_check['problem']}", flush=True)
        return 2
    if not _lp.is_toolkit(_lp.translate()):
        print("@@fail toolkit The translation toolkit (dq11tool) was not found; run get-toolkit first.", flush=True)
        return 2
    state = {} if redo else load_state()
    if state.get("rom") and state["rom"] != str(rom):
        state = {}  # another dump: start over
    state["rom"] = str(rom)
    state.setdefault("done", {})
    state["complete"] = False
    save_state(state)
    env = dict(os.environ, PYTHONIOENCODING="utf-8", PYTHONUNBUFFERED="1",
               DQXI_ROM=str(rom), DQXI_TRANSLATE_ROOT=str(_lp.translate()))
    steps = [s for s in STEPS if not only or s[0] in only]
    for n, (sid, label, minutes, needs, cmd) in enumerate(steps, 1):
        print(f"@@step {n} {len(steps)} {sid} {label}", flush=True)
        if sid in state["done"]:
            print(f"@@skip {sid} already done", flush=True)
            continue
        if needs and shutil.which(needs) is None:
            print(f"@@skip {sid} {needs} is not installed (optional; models look plainer without it)", flush=True)
            continue
        start = time.time()
        if cmd == "verify_hashes":
            problem = verify_hashes()
            if problem:
                print(f"warning: {problem}", flush=True)
            code = 0
        elif cmd == "spica_maps":
            code = spica_maps()
            if code == -1:
                print(f"@@skip {sid} needs the Rust tools or .NET (optional; models look plainer without it)", flush=True)
                continue
            if code:
                print(f"@@skip {sid} the material dumper failed (optional; continuing)", flush=True)
                continue
        else:
            code = subprocess.run(cmd(), cwd=REPO, env=env).returncode
        if code:
            print(f"@@fail {sid} {label} failed (exit {code}); see the log above. Run again to retry from here.",
                  flush=True)
            save_state(state)
            return code
        state["done"][sid] = round(time.time() - start, 1)
        save_state(state)
        print(f"@@done {sid} {state['done'][sid]}", flush=True)
    state["complete"] = all(s[0] in state["done"] for s in STEPS if s[3] is None)  # optional steps may be skipped
    save_state(state)
    print("@@finished", flush=True)
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("check")
    p = sub.add_parser("set-rom")
    p.add_argument("path", type=Path)
    p = sub.add_parser("set-toolkit")
    p.add_argument("path", type=Path)
    sub.add_parser("get-toolkit")
    sub.add_parser("install-packages")
    p = sub.add_parser("run")
    p.add_argument("--redo", action="store_true", help="ignore finished steps and start over")
    p.add_argument("--only", nargs="*", help="step ids: " + " ".join(s[0] for s in STEPS))
    a = ap.parse_args(argv)

    if a.cmd == "check":
        print("@@status " + json.dumps(status()), flush=True)
        return 0
    if a.cmd == "set-rom":
        path = a.path.expanduser().resolve()
        res = check_rom(path)
        if not res["ok"]:
            print(res["problem"], file=sys.stderr)
            return 1
        _lp.save(rom=path)
        print(f"Game dump set: {path}")
        return 0
    if a.cmd == "set-toolkit":
        path = a.path.expanduser().resolve()
        if not _lp.is_toolkit(path):
            print(f"{path} has no dq11tool/ctr/formats.py; choose the folder of the translation tool "
                  "checkout (the one that contains dq11tool/).", file=sys.stderr)
            return 1
        _lp.save(translate_root=path)
        print(f"Translation toolkit set: {path}")
        return 0
    if a.cmd == "get-toolkit":
        dest = _lp.TRANSLATE_CLONE
        if _lp.is_toolkit(dest):
            print(f"Already there: {dest}")
            _lp.save(translate_root=dest)
            return 0
        if not git_available():
            print("git is not installed. Install it from https://git-scm.com/download/win, or download "
                  f"the toolkit as a ZIP from {_lp.TRANSLATE_URL[:-4]} and choose its folder.", file=sys.stderr)
            return 1
        dest.parent.mkdir(parents=True, exist_ok=True)
        print(f"Cloning {_lp.TRANSLATE_URL} -> {dest}", flush=True)
        r = subprocess.run(["git", "clone", "--depth", "1", _lp.TRANSLATE_URL, str(dest)])
        if r.returncode or not _lp.is_toolkit(dest):
            print("git clone failed; check your internet connection.", file=sys.stderr)
            return 1
        _lp.save(translate_root=dest)
        print(f"Translation toolkit ready: {dest}")
        return 0
    if a.cmd == "install-packages":
        names = list(PACKAGES.values()) + list(OPTIONAL_PACKAGES.values())
        print("pip install " + " ".join(names), flush=True)
        r = subprocess.run(py("-m", "pip", "install", "--upgrade", *list(PACKAGES.values())))
        if r.returncode:
            return r.returncode
        # optional extras: best effort (keystone has no wheel on some Python versions)
        subprocess.run(py("-m", "pip", "install", *list(OPTIONAL_PACKAGES.values())))
        missing = [m for m in PACKAGES if importlib.util.find_spec(m) is None]
        print("Required packages installed." if not missing else f"Still missing: {missing}")
        return 1 if missing else 0
    if a.cmd == "run":
        return run(a.redo, a.only)
    return 1


if __name__ == "__main__":
    sys.exit(main())
