#!/usr/bin/env python3
"""Generic glTF / GLB character (NPC) model importer for DQXI Studio (B2).

Skins an imported glTF/GLB onto an unused retail character variant (e.g.
``cha04401c``) keeping its donor skeleton intact so all retail NPC idle, talk,
and walk animations play automatically, and optionally points a region's
``npc_list`` row at the imported variant.

Usage:
    python -m tools.character_import list-free
    python -m tools.character_import inspect-donor cha04401c
    python -m tools.character_import import --spec spec.json
"""
from __future__ import annotations

import argparse
import json
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools.export_mod import stage_member  # noqa: E402
from tools.monster_import import (  # noqa: E402
    BCHBUILD,
    ROMFS_3D,
    LoadedSource,
    _extract_member,
    _parse_donor_bch,
    _scale_verts,
    _split_mesh_for_palette,
    _write_preview_obj,
)
from tools.pack import Pack  # noqa: E402
from tools.patch_asset import rebuild_pack  # noqa: E402

GAMECMN = ROOT / "game_data" / "packs" / "gamecmn"
REGION_PACKS = ROOT / "game_data" / "packs" / "param" / "region"


def _load_res_model3d() -> tuple[list[str], dict[str, int]]:
    raw = (GAMECMN / "res_model3d.bxon").read_bytes()
    cnt, rel = struct.unpack_from("<II", raw, 0x20)
    start = 0x24 + rel
    names: list[str] = []
    by_name: dict[str, int] = {}
    for i in range(cnt):
        off = start + i * 12
        srel = struct.unpack_from("<I", raw, off)[0]
        so = off + srel
        end = raw.find(b"\0", so)
        name = raw[so : (end if end != -1 else len(raw))].decode("ascii", "replace")
        names.append(name)
        if name and name not in by_name:
            by_name[name] = i
    return names, by_name


def _used_character_models() -> set[str]:
    names, _ = _load_res_model3d()
    used: set[str] = set()
    for p in sorted(REGION_PACKS.glob("r*/npc_list.bxon")):
        raw = p.read_bytes()
        if len(raw) < 0x2C:
            continue
        cnt, rel = struct.unpack_from("<II", raw, 0x20)
        st = 0x24 + rel
        for i in range(cnt):
            row_off = st + i * 26
            if row_off + 26 > len(raw):
                break
            w7 = struct.unpack_from("<H", raw, row_off + 7 * 2)[0]
            w9 = struct.unpack_from("<H", raw, row_off + 9 * 2)[0]
            var = w9 & 0xFF
            if w7 < len(names) and names[w7] and var < 26:
                used.add(f"{names[w7]}{chr(97 + var)}")
    return used


def list_free() -> dict:
    _, by_name = _load_res_model3d()
    used = _used_character_models()
    model_dir = ROMFS_3D / "model"
    free: list[dict] = []
    for p in sorted(model_dir.glob("cha*_h.pack")):
        code = p.stem[:-2]
        if len(code) < 2 or not (model_dir / f"{code}_l.pack").is_file():
            continue
        if code in used:
            continue
        base, var = code[:-1], code[-1]
        if base not in by_name or not ("a" <= var <= "z"):
            continue
        free.append(
            {
                "code": code,
                "base": base,
                "variant": var,
                "res_model3d": by_name[base],
            }
        )
    # Put emulator-proven townsman donor cha04401c first if present
    free.sort(key=lambda e: (0 if e["code"] == "cha04401c" else 1, e["code"]))
    return {"free_models": free}


def inspect_donor(code: str) -> dict:
    h_bytes = _extract_member(f"model/{code}_h.pack", f"model/{code}_h/{code}_h.bch", f"{code}_h.bch")
    l_bytes = _extract_member(f"model/{code}_l.pack", f"model/{code}_l/{code}_l.bch", f"{code}_l.bch")
    donor_h = _parse_donor_bch(h_bytes) if h_bytes else None
    donor_l = _parse_donor_bch(l_bytes) if l_bytes else None
    ref = donor_h or donor_l
    if ref is None:
        raise FileNotFoundError(f"character model {code} not found")
    bones = ref["bones"]
    first_mesh = next((i for i, b in enumerate(bones) if b["name"] == "mesh"), len(bones))
    joint_names = [b["name"] for b in bones[2:first_mesh]]
    top_scale = float(bones[0]["s"][0]) if bones and bones[0].get("s") else 1.0
    return {
        "code": code,
        "base": code[:-1] if len(code) > 1 else code,
        "variant": code[-1:] if len(code) > 1 else "a",
        "has_h": h_bytes is not None,
        "has_l": l_bytes is not None,
        "top_scale": round(top_scale, 4),
        "bones": joint_names,
    }


def _patch_npc_list(region: int, npc_row: int, donor: str, mod_dir: Path, work_dir: Path) -> Path:
    _, by_name = _load_res_model3d()
    base, var_ch = donor[:-1], donor[-1]
    if base not in by_name or not ("a" <= var_ch <= "z"):
        raise ValueError(f"donor {donor!r} has no res_model3d entry")
    m3d_idx = by_name[base]
    var_idx = ord(var_ch) - ord("a")

    mod_pack = mod_dir / "romfs" / "param" / "region" / f"r{region:03d}.pack"
    if mod_pack.is_file():
        pk = Pack.parse(mod_pack.read_bytes())
        raw_bytes = next((e.data for e in pk.entries if e.name == "npc_list.bxon"), None)
        if raw_bytes is None:
            raw_bytes = (REGION_PACKS / f"r{region:03d}" / "npc_list.bxon").read_bytes()
    else:
        retail = REGION_PACKS / f"r{region:03d}" / "npc_list.bxon"
        if not retail.is_file():
            raise FileNotFoundError(f"missing {retail}")
        raw_bytes = retail.read_bytes()

    raw = bytearray(raw_bytes)
    cnt, rel = struct.unpack_from("<II", raw, 0x20)
    if not (0 <= npc_row < cnt):
        raise IndexError(f"npc_row {npc_row} out of range for r{region:03d} (count {cnt})")
    row_off = 0x24 + rel + npc_row * 26
    struct.pack_into("<H", raw, row_off + 7 * 2, m3d_idx)
    w9 = struct.unpack_from("<H", raw, row_off + 9 * 2)[0]
    struct.pack_into("<H", raw, row_off + 9 * 2, (w9 & 0xFF00) | var_idx)

    out_bxon = work_dir / f"r{region:03d}_npc_list.bxon"
    out_bxon.write_bytes(bytes(raw))
    stage_member(
        f"param/region/r{region:03d}.pack",
        "npc_list.bxon",
        out_bxon,
        mod_dir,
        work_dir=work_dir / "staged",
    )
    return out_bxon


def run_import(spec: dict) -> dict:
    source_path = Path(spec["source"])
    if not source_path.is_absolute():
        source_path = ROOT / source_path
    donor = str(spec["donor"])
    scale = float(spec.get("scale", 1.0))
    top_scale = float(spec.get("top_scale", 0.96))
    bone_map: dict[str, str] = {str(k): str(v) for k, v in (spec.get("bone_map") or {}).items() if v}
    region = int(spec.get("region", 0))
    npc_row = int(spec.get("npc_row", -1))
    update_npc_list = bool(spec.get("update_npc_list", True))
    mod_dir = Path(spec.get("mod_dir") or (ROOT / "mod"))
    if not mod_dir.is_absolute():
        mod_dir = ROOT / mod_dir
    work_dir = Path(spec.get("work_dir") or (ROOT / "build" / "character_import" / donor))
    if not work_dir.is_absolute():
        work_dir = ROOT / work_dir
    work_dir.mkdir(parents=True, exist_ok=True)

    src = LoadedSource(source_path)
    if not src.meshes:
        raise ValueError("source glTF/GLB contains no triangle meshes")
    if not src.joints:
        raise ValueError("source glTF/GLB contains no skeleton/nodes")

    scaled_meshes = [{**m, "verts": _scale_verts(m["verts"], scale)} for m in src.meshes]
    tex_paths: list[Path] = []
    for mi, mat in enumerate(src.materials):
        tp = work_dir / f"tex_{mi}.png"
        mat["image"].save(tp)
        tex_paths.append(tp)

    preview_obj = _write_preview_obj(src, scaled_meshes, tex_paths, work_dir)
    staged: list[str] = []
    warnings: list[str] = []

    for lod in ("h", "l"):
        code_lod = f"{donor}_{lod}"
        bch_bytes = _extract_member(f"model/{code_lod}.pack", f"model/{code_lod}/{code_lod}.bch", f"{code_lod}.bch")
        if bch_bytes is None:
            raise FileNotFoundError(f"missing donor BCH for {code_lod}")
        donor_bch = work_dir / f"donor_{code_lod}.bch"
        donor_bch.write_bytes(bch_bytes)
        donor_meta = _parse_donor_bch(bch_bytes)
        bones = donor_meta["bones"]
        by_name = {b["name"]: i for i, b in enumerate(bones)}
        fallback_bone = by_name.get("Spine02", by_name.get("Hips", min(2, len(bones) - 1)))

        src_to_donor: dict[int, int] = {}
        for ji, j in enumerate(src.joints):
            mapped = bone_map.get(j["name"], "")
            if mapped in by_name:
                src_to_donor[ji] = by_name[mapped]

        if not src_to_donor and lod == "h":
            warnings.append(f"no source bones matched donor skeleton; skinned to {bones[fallback_bone]['name']}")

        def resolve_donor_bone(ji: int) -> int:
            cur = ji
            while cur >= 0:
                if cur in src_to_donor:
                    return src_to_donor[cur]
                cur = src.joints[cur]["parent"]
            return fallback_bone

        def bone_resolver(v: dict) -> tuple[int, float, int, float]:
            d0 = resolve_donor_bone(v["b0"])
            d1 = resolve_donor_bone(v["b1"])
            if d0 == d1:
                return d0, 1.0, d0, 0.0
            return d0, v["w0"], d1, v["w1"]

        textures = [{"name": f"imp_{donor}_{mi}", "png": str(tp), "format": "RGBA8"} for mi, tp in enumerate(tex_paths)]
        materials = []
        for mi, mat in enumerate(src.materials):
            m_spec = {
                "name": f"imp_{donor}_MT_{mi}",
                "template": donor_meta["template_mat"],
                "tex0": f"imp_{donor}_{mi}",
                "cull": mat["cull"],
            }
            if mat["alpha_test"] is not None:
                m_spec["alpha_test"] = mat["alpha_test"]
            materials.append(m_spec)

        meshes_spec = []
        for sm in scaled_meshes:
            for b_verts, b_tris in _split_mesh_for_palette(sm["verts"], sm["tris"], bone_resolver):
                meshes_spec.append(
                    {
                        "material": f"imp_{donor}_MT_{sm['material']}",
                        "template_mesh": donor_meta["template_mesh"],
                        "skin": "smooth",
                        "verts": b_verts,
                        "tris": b_tris,
                    }
                )

        sp_json = {
            "donor": str(donor_bch),
            "keep_textures": True,
            "bone_scale": {"Top": top_scale},
            "textures": textures,
            "materials": materials,
            "meshes": meshes_spec,
        }
        sp_path = work_dir / f"{code_lod}_spec.json"
        sp_path.write_text(json.dumps(sp_json), encoding="utf-8")
        out_bch = work_dir / f"{code_lod}.bch"
        res = subprocess.run([str(BCHBUILD), "build", str(sp_path), str(out_bch)], capture_output=True, text=True)
        if res.returncode != 0:
            raise RuntimeError(f"BchBuild build {code_lod} failed:\n{res.stdout[-1500:]}\n{res.stderr[-1500:]}")

        out_pack = mod_dir / "romfs" / "3d" / "model" / f"{code_lod}.pack"
        rebuild_pack(ROMFS_3D / "model" / f"{code_lod}.pack", f"{code_lod}.bch", out_bch, out_pack)
        staged.append(f"3d/model/{code_lod}.pack")

    npc_updated = False
    if update_npc_list and region >= 1 and npc_row >= 0:
        _patch_npc_list(region, npc_row, donor, mod_dir, work_dir)
        staged.append(f"param/region/r{region:03d}.pack")
        npc_updated = True

    return {
        "donor": donor,
        "staged": staged,
        "preview_obj": str(preview_obj),
        "npc_list_updated": npc_updated,
        "region": region,
        "npc_row": npc_row,
        "warnings": warnings,
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)

    sub.add_parser("list-free", help="list unused cha* character model variants")

    p_don = sub.add_parser("inspect-donor", help="inspect a donor character model skeleton")
    p_don.add_argument("code", help="character model code (e.g. cha04401c)")

    p_imp = sub.add_parser("import", help="skin and stage a glTF/GLB character onto a donor model")
    p_imp.add_argument("--spec", required=True, help="JSON spec path, or '-' for stdin")

    args = ap.parse_args()
    try:
        if args.cmd == "list-free":
            res = list_free()
        elif args.cmd == "inspect-donor":
            res = inspect_donor(args.code)
        else:
            raw = sys.stdin.read() if args.spec == "-" else Path(args.spec).read_text(encoding="utf-8")
            res = run_import(json.loads(raw))
    except Exception as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(json.dumps(res))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
