#!/usr/bin/env python3
"""Install the mod into the user's own Azahar / Citra (docs/EDITOR_GAPS_PLAN.md 6.1).

Azahar (and AzaharPlus, Citra) load a LayeredFS mod from ``%APPDATA%/<emulator>/load/mods/<title id>/`` laid out as
``romfs/`` plus ``exefs/code.bin``. The Luma export puts ``code.bin`` next to ``romfs/`` instead, so this tool exports a
Luma build with a whole ``code.bin`` (``tools/export_mod.py --target luma --code bin``; it includes the English patch
files as version base) and copies it into the emulator's layout.

A mod folder that is not ours is moved to ``<title id>.bak-<date>`` first; ``remove`` deletes our install and puts the
newest backup back. Our installs carry a ``.dqxi_editor`` marker.

    python -m tools.azahar_install status
    python -m tools.azahar_install install [--profile AzaharPlus] [--mod mod] [--no-export]
    python -m tools.azahar_install remove [--profile AzaharPlus]
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TITLE = "0004000000199200"
PROFILES = ("AzaharPlus", "Azahar", "Citra")
EXPORT = ROOT / "build" / "azahar_export"
MARKER = ".dqxi_editor"


def profiles() -> list[Path]:
    base = Path(os.environ.get("APPDATA", Path.home() / "AppData" / "Roaming"))
    return [base / p for p in PROFILES if (base / p).is_dir()]


def pick(name: str | None) -> Path:
    found = profiles()
    if name:
        for p in found:
            if p.name.lower() == name.lower():
                return p
        raise SystemExit(f"no {name} profile in %APPDATA% (found: {', '.join(p.name for p in found) or 'none'})")
    if not found:
        raise SystemExit("no Azahar, AzaharPlus or Citra profile in %APPDATA%: start the emulator once")
    return found[0]


def target(profile: Path) -> Path:
    return profile / "load" / "mods" / TITLE


def backups(profile: Path) -> list[Path]:
    return sorted(target(profile).parent.glob(f"{TITLE}.bak-*"))


def status() -> list[dict]:
    out = []
    for p in profiles():
        t = target(p)
        out.append({"profile": p.name, "path": str(t), "installed": t.is_dir(), "ours": (t / MARKER).is_file(),
                    "when": (t / MARKER).read_text(encoding="utf-8").strip() if (t / MARKER).is_file() else "",
                    "backups": [b.name for b in backups(p)]})
    return out


def export(mod: Path) -> Path:
    r = subprocess.run([sys.executable, str(ROOT / "tools" / "export_mod.py"), "--target", "luma", "--code", "bin", "--allow-new-files", "--mod", str(mod),
                        "--out", str(EXPORT)], cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if r.returncode:
        raise SystemExit("export failed:\n" + (r.stdout[-2000:] + r.stderr[-2000:]))
    return EXPORT


def install(profile: Path, src: Path) -> Path:
    title = src / "luma" / "titles" / TITLE
    if not (title / "romfs").is_dir():
        raise SystemExit(f"no Luma export in {title}")
    t = target(profile)
    if t.is_dir() and not (t / MARKER).is_file():
        bak = t.with_name(f"{TITLE}.bak-{dt.datetime.now():%Y%m%d-%H%M%S}")
        t.rename(bak)
        print(f"backed up the existing mod to {bak.name}")
    elif t.is_dir():
        shutil.rmtree(t)
    t.mkdir(parents=True)
    shutil.copytree(title / "romfs", t / "romfs")
    code = title / "code.bin"
    if code.is_file():
        (t / "exefs").mkdir()
        shutil.copyfile(code, t / "exefs" / "code.bin")
    (t / MARKER).write_text(f"{dt.datetime.now():%Y-%m-%d %H:%M}\n", encoding="utf-8")
    return t


def remove(profile: Path) -> str:
    t = target(profile)
    if t.is_dir():
        if not (t / MARKER).is_file():
            raise SystemExit(f"{t} was not installed by the editor; leaving it alone")
        shutil.rmtree(t)
    b = backups(profile)
    if b:
        b[-1].rename(t)
        return f"removed; restored {b[-1].name}"
    return "removed"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("status")
    i = sub.add_parser("install")
    i.add_argument("--profile", choices=PROFILES)
    i.add_argument("--mod", type=Path, default=ROOT / "mod")
    i.add_argument("--no-export", action="store_true", help=f"install the last export in {EXPORT.relative_to(ROOT)}")
    r = sub.add_parser("remove")
    r.add_argument("--profile", choices=PROFILES)
    a = ap.parse_args()
    if a.cmd == "status":
        print(json.dumps(status()))
        return 0
    profile = pick(a.profile)
    if a.cmd == "install":
        src = EXPORT if a.no_export else export(a.mod)
        t = install(profile, src)
        print(f"installed into {profile.name}: {t}")
    else:
        print(f"{profile.name}: {remove(profile)}")
    print(json.dumps(status()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
