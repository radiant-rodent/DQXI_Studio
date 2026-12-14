#!/usr/bin/env python3
"""Add a field animation map (field.bxon) to a monster family's _fld.pack.

Monster field motion packs (`3d/motion/<family>_fld.pack`) need `field.bxon`
(BXON `ActionSequenceBin`) mapping field actions (`Nut`, `Walk`, `Run`, ...) to
clip names (`cblm_idle0`, `cblm_walk_f`, `cblm_run_f`, ...). Packs without
`field.bxon` (m146, m148, m160, m162, m163) never play any field clip.

Usage:
    python tools/field_anim_map.py add m160
    python tools/field_anim_map.py add m160 --donor m161 --mod build/emu_test/a2
"""
from __future__ import annotations

import argparse
import json
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools.pack import Pack  # noqa: E402
from tools.patch_asset import rebuild_pack  # noqa: E402

MOTION_DIR = ROOT / "game_data" / "romfs" / "3d" / "motion"
BCH_BUILD = ROOT / "tools" / "bch_build" / "bin" / "Release" / "net9.0" / "BchBuild.exe"


def parse_field_bxon_clips(data: bytes) -> list[tuple[str, list[str]]]:
    """Decode ActionSequenceBin (`field.bxon`) -> [(action_name, [clip_names...]), ...]."""
    if len(data) < 0x34 or data[:4] != b"BXON":
        raise ValueError("not a valid BXON ActionSequenceBin")
    count, rel = struct.unpack_from("<II", data, 0x2C)
    base = 0x30 + rel
    out: list[tuple[str, list[str]]] = []
    for i in range(count):
        e = base + i * 56
        if e + 56 > len(data):
            raise ValueError("truncated ActionSequenceBin entry")
        nrel = struct.unpack_from("<I", data, e + 0x30)[0]
        aname = ""
        if nrel:
            npos = (e + 0x30 + nrel) & 0xFFFFFFFF
            if npos < len(data):
                end = data.find(b"\0", npos)
                aname = data[npos : (end if end != -1 else len(data))].decode("ascii", "replace")
        ccount, crel = struct.unpack_from("<II", data, e + 0x08)
        clips: list[str] = []
        if ccount and crel:
            cbase = (e + 0x0C + crel) & 0xFFFFFFFF
            for j in range(ccount):
                ce = cbase + j * 20
                if ce + 20 > len(data):
                    break
                srel = struct.unpack_from("<I", data, ce)[0]
                if srel:
                    spos = (ce + srel) & 0xFFFFFFFF
                    if spos < len(data):
                        end = data.find(b"\0", spos)
                        clip = data[spos : (end if end != -1 else len(data))].decode("ascii", "replace")
                        if clip:
                            clips.append(clip)
        out.append((aname, clips))
    return out


def bch_clip_names(bch_bytes: bytes) -> set[str]:
    """Extract clip names from a motion BCH using BchBuild.exe clipdump."""
    if not BCH_BUILD.is_file():
        raise FileNotFoundError(f"BchBuild.exe not found at {BCH_BUILD}")
    with tempfile.TemporaryDirectory() as td:
        fp = Path(td) / "motion_fld.bch"
        fp.write_bytes(bch_bytes)
        res = subprocess.run([str(BCH_BUILD), "clipdump", str(fp)], capture_output=True, text=True)
    if res.returncode != 0:
        raise RuntimeError(f"BchBuild clipdump failed: {(res.stderr or res.stdout).strip()}")
    names: set[str] = set()
    for line in res.stdout.splitlines():
        parts = line.strip().split()
        if parts:
            names.add(parts[0])
    return names


def _donor_clips(pack_path: Path) -> set[str] | None:
    pk = Pack.parse(pack_path.read_bytes())
    bx = next((e.data for e in pk.entries if e.name == "field.bxon"), None)
    if bx is None:
        return None
    clips: set[str] = set()
    for _, c_list in parse_field_bxon_clips(bx):
        clips.update(c_list)
    return clips


def find_matching_donor(target_clips: set[str], donor: str | None = None) -> tuple[str, Path, list[str]]:
    """Find a donor `_fld.pack` whose `field.bxon` references only clips in `target_clips`."""
    if donor is not None:
        pk_path = MOTION_DIR / f"{donor}_fld.pack"
        if not pk_path.is_file():
            raise FileNotFoundError(f"donor pack {pk_path} not found")
        clips = _donor_clips(pk_path)
        if clips is None:
            raise ValueError(f"donor {donor} has no field.bxon")
        missing = sorted(clips - target_clips)
        if missing:
            raise ValueError(
                f"donor {donor} references clip(s) missing from target motion_fld.bch: {', '.join(missing)}"
            )
        return donor, pk_path, sorted(clips)

    m161 = MOTION_DIR / "m161_fld.pack"
    if m161.is_file():
        clips = _donor_clips(m161)
        if clips is not None and clips <= target_clips:
            return "m161", m161, sorted(clips)

    for pk_path in sorted(MOTION_DIR.glob("*_fld.pack")):
        pk = Pack.parse(pk_path.read_bytes())
        names = {e.name for e in pk.entries}
        if names != {"motion_fld.bch", "field.bxon"}:
            continue
        bx = next(e.data for e in pk.entries if e.name == "field.bxon")
        clips = {c for _, c_list in parse_field_bxon_clips(bx) for c in c_list}
        if clips and clips <= target_clips:
            fam = pk_path.stem[:-4] if pk_path.stem.endswith("_fld") else pk_path.stem
            return fam, pk_path, sorted(clips)

    raise ValueError(
        f"no retail 2-member _fld.pack matches target clips ({', '.join(sorted(target_clips))})"
    )


def add_field_anim_map(family: str, mod_dir: Path, donor: str | None = None) -> dict:
    """Stage `<family>_fld.pack` into `mod_dir/romfs/3d/motion/` with a matching `field.bxon`."""
    mod_pack = mod_dir / "romfs" / "3d" / "motion" / f"{family}_fld.pack"
    retail_pack = MOTION_DIR / f"{family}_fld.pack"
    src_pack = mod_pack if mod_pack.is_file() else retail_pack
    if not src_pack.is_file():
        raise FileNotFoundError(f"motion pack not found for {family}: {retail_pack}")

    pk = Pack.parse(src_pack.read_bytes())
    bch = next((e.data for e in pk.entries if e.name == "motion_fld.bch"), None)
    if bch is None:
        raise ValueError(f"{src_pack} has no motion_fld.bch")

    target_clips = bch_clip_names(bch)
    donor_name, donor_pack, donor_clips = find_matching_donor(target_clips, donor=donor)

    out_pack = mod_dir / "romfs" / "3d" / "motion" / f"{family}_fld.pack"
    with tempfile.TemporaryDirectory() as td:
        tmp_bch = Path(td) / "motion_fld.bch"
        tmp_bch.write_bytes(bch)
        rebuild_pack(donor_pack, "motion_fld.bch", tmp_bch, out_pack)

    return {
        "family": family,
        "donor": donor_name,
        "clips": donor_clips,
        "out": str(out_pack),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p_add = sub.add_parser("add", help="add field.bxon from a matching donor to a monster's _fld.pack")
    p_add.add_argument("family", help="monster model family (e.g. m160)")
    p_add.add_argument("--donor", default=None, help="explicit donor family (default: auto, preferring m161)")
    p_add.add_argument("--mod", default=str(ROOT / "mod"), help="mod directory (default: mod)")
    args = ap.parse_args()

    try:
        res = add_field_anim_map(args.family, Path(args.mod), donor=args.donor)
    except Exception as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    print(json.dumps(res))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
