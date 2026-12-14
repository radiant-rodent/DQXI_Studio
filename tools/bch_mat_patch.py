#!/usr/bin/env python3
"""Read and patch per-material UV transforms, light set, and vertex color/glow in a BCH file in place (same file size).

H3DMaterial entries (inline array, stride 0x2C at `model0 + 0x34`) point at fixed-size
`H3DMaterialParams` records in the Contents section:
  +0x10  2*f32  TextureCoords[0].Scale       (U, V tiling; negative flips)
  +0x18  f32    TextureCoords[0].Rotation    (radians)
  +0x1C  2*f32  TextureCoords[0].Translation (U, V offset)
  +0x54  u16    LightSetIndex                (which BCH light set lights this material)

Vertex color/glow edits scale each vertex's color attribute (PICA attribute 3) in-place
inside the VBO of every mesh using that material (same file size, zero pointer shifts).
"""
from __future__ import annotations

import argparse
import json
import math
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from tools.model_tool import BchParser

MAT_STRIDE = 0x2C


def _read_cstr(buf: bytes, off: int) -> str:
    if off <= 0 or off >= len(buf):
        return ""
    end = buf.find(b"\0", off)
    if end < 0:
        return ""
    return buf[off:end].decode("latin1", errors="replace")


def read_materials(bch: bytes) -> list[dict]:
    parser = BchParser(bch)
    rel = parser._relocated()
    mptr, mcnt, _ = struct.unpack_from("<3I", rel, parser.hdr_off)
    if mcnt <= 0 or mptr + 4 > len(rel):
        return []
    mod0 = struct.unpack_from("<I", rel, mptr)[0]
    if mod0 + 0x40 > len(rel):
        return []
    mat_ptr, mat_cnt, _ = struct.unpack_from("<3I", rel, mod0 + 0x34)
    if mat_cnt <= 0 or mat_cnt > 1024 or mat_ptr + mat_cnt * MAT_STRIDE > len(rel):
        return []
    out: list[dict] = []
    for i in range(mat_cnt):
        base = mat_ptr + i * MAT_STRIDE
        mp = struct.unpack_from("<I", rel, base)[0]
        if mp + 0x90 > len(rel):
            continue
        tex0 = _read_cstr(rel, struct.unpack_from("<I", rel, base + 0x1C)[0])
        name = _read_cstr(rel, struct.unpack_from("<I", rel, base + 0x28)[0])
        sx, sy = struct.unpack_from("<2f", rel, mp + 0x10)
        rot = struct.unpack_from("<f", rel, mp + 0x18)[0]
        tx, ty = struct.unpack_from("<2f", rel, mp + 0x1C)
        lset = struct.unpack_from("<H", rel, mp + 0x54)[0]
        out.append({
            "index": i,
            "mp_offset": mp,
            "name": name,
            "tex0": tex0,
            "uv_scale": [sx, sy],
            "uv_rot": rot,
            "uv_offset": [tx, ty],
            "light_set": lset,
        })
    return out


def _patch_vbo_colors(bch: bytes, out: bytearray, mat_tint_by_index: dict[int, tuple[float, float, float, float]]) -> int:
    """Scale vertex color (attribute 3) in-place in the VBO for meshes assigned to edited materials."""
    if not mat_tint_by_index:
        return 0
    parser = BchParser(bch)
    models = parser.parse_models("mat_patch", dedupe=False)
    meshes = [m for model in models for m in model.meshes if m.positions and m.indices]
    mesh_mats = parser._mesh_material_indices()
    patched_verts = 0
    seen_vbo_spans: set[tuple[int, int]] = set()
    for mi, mesh in enumerate(meshes):
        mat_idx = mesh_mats[mi] if mi < len(mesh_mats) else -1
        if mat_idx not in mat_tint_by_index:
            continue
        mr, mg, mb, ma = mat_tint_by_index[mat_idx]
        if abs(mr - 1.0) < 1e-4 and abs(mg - 1.0) < 1e-4 and abs(mb - 1.0) < 1e-4 and abs(ma - 1.0) < 1e-4:
            continue
        col_attr = next((a for a in mesh.layout if a.get("name") == 3), None)
        if col_attr is None or mesh.vbo_abs <= 0 or mesh.stride <= 0:
            continue
        c_off = int(col_attr["offset"])
        c_fmt = int(col_attr["format"])
        c_elems = int(col_attr["elements"])
        span = (mesh.vbo_abs, mesh.vertex_count)
        if span in seen_vbo_spans:
            continue
        seen_vbo_spans.add(span)
        mults = (mr, mg, mb, ma)
        for vi in range(mesh.vertex_count):
            base = mesh.vbo_abs + vi * mesh.stride + c_off
            if c_fmt == 1:  # u8 RGBA
                if base + c_elems > len(out):
                    break
                for c in range(min(c_elems, 4)):
                    v = int(round(out[base + c] * mults[c]))
                    out[base + c] = max(0, min(255, v))
                patched_verts += 1
            elif c_fmt == 0:  # i8 RGBA
                if base + c_elems > len(out):
                    break
                for c in range(min(c_elems, 4)):
                    raw_v = struct.unpack_from("<b", out, base + c)[0]
                    v = int(round(raw_v * mults[c]))
                    struct.pack_into("<b", out, base + c, max(-128, min(127, v)))
                patched_verts += 1
            elif c_fmt == 3:  # f32 RGBA
                if base + c_elems * 4 > len(out):
                    break
                for c in range(min(c_elems, 4)):
                    v = struct.unpack_from("<f", out, base + c * 4)[0] * mults[c]
                    struct.pack_into("<f", out, base + c * 4, max(0.0, min(1.0, v)))
                patched_verts += 1
    return patched_verts


def _patch_vbo_uvs(bch: bytes, out: bytearray, uv_edits_by_index: dict[int, list[tuple[float, float, float, float]]]) -> int:
    """Apply per-vertex UV deltas `[(orig_u, orig_v, du, dv), ...]` in-place in VBO TexCoord0 (attribute 4)."""
    if not uv_edits_by_index:
        return 0
    parser = BchParser(bch)
    models = parser.parse_models("uv_patch", dedupe=False)
    meshes = [m for model in models for m in model.meshes if m.positions and m.indices]
    mesh_mats = parser._mesh_material_indices()
    patched = 0
    seen_vbo_spans: set[tuple[int, int]] = set()
    for mi, mesh in enumerate(meshes):
        mat_idx = mesh_mats[mi] if mi < len(mesh_mats) else -1
        edits = uv_edits_by_index.get(mat_idx)
        if not edits:
            continue
        uv_attr = next((a for a in mesh.layout if a.get("name") == 4), None)
        if uv_attr is None or mesh.vbo_abs <= 0 or mesh.stride <= 0:
            continue
        u_off = int(uv_attr["offset"])
        u_fmt = int(uv_attr["format"])
        u_scale = float(uv_attr.get("scale", 1.0)) or 1.0
        span = (mesh.vbo_abs, mesh.vertex_count)
        if span in seen_vbo_spans:
            continue
        seen_vbo_spans.add(span)
        for vi in range(min(mesh.vertex_count, len(mesh.uvs))):
            ou, ov = mesh.uvs[vi]
            # Find matching UV edit by original (u, v) within tolerance
            match = next((e for e in edits if abs(e[0] - ou) < 1e-3 and abs(e[1] - ov) < 1e-3), None)
            if match is None:
                continue
            nu, nv = ou + match[2], ov + match[3]
            base = mesh.vbo_abs + vi * mesh.stride + u_off
            if u_fmt == 2:  # i16
                if base + 4 > len(out):
                    break
                qu = max(-32768, min(32767, int(round(nu / u_scale))))
                qv = max(-32768, min(32767, int(round(nv / u_scale))))
                struct.pack_into("<2h", out, base, qu, qv)
                patched += 1
            elif u_fmt == 3:  # f32
                if base + 8 > len(out):
                    break
                struct.pack_into("<2f", out, base, nu, nv)
                patched += 1
            elif u_fmt == 1:  # u8
                if base + 2 > len(out):
                    break
                qu = max(0, min(255, int(round(nu / u_scale))))
                qv = max(0, min(255, int(round(nv / u_scale))))
                struct.pack_into("<2B", out, base, qu, qv)
                patched += 1
            elif u_fmt == 0:  # i8
                if base + 2 > len(out):
                    break
                qu = max(-128, min(127, int(round(nu / u_scale))))
                qv = max(-128, min(127, int(round(nv / u_scale))))
                struct.pack_into("<2b", out, base, qu, qv)
                patched += 1
    return patched


def patch_materials(bch: bytes, edits: list[dict]) -> bytes:
    """Apply per-material UV transform, light_set, and vertex color/glow tint edits in place."""
    mats = read_materials(bch)
    if not mats or not edits:
        return bch
    out = bytearray(bch)
    by_name = {m["name"]: m for m in mats if m["name"]}
    vbo_tints: dict[int, tuple[float, float, float, float]] = {}
    uv_edits: dict[int, list[tuple[float, float, float, float]]] = {}

    for ed in edits:
        target = None
        if ed.get("name") and ed["name"] in by_name:
            target = by_name[ed["name"]]
        elif "index" in ed:
            idx = int(ed["index"])
            if 0 <= idx < len(mats):
                target = mats[idx]
        if target is None:
            continue
        mp = target["mp_offset"]
        if "uv_scale" in ed and len(ed["uv_scale"]) == 2:
            sx, sy = float(ed["uv_scale"][0]), float(ed["uv_scale"][1])
            if math.isfinite(sx) and math.isfinite(sy):
                struct.pack_into("<2f", out, mp + 0x10, sx, sy)
        if "uv_rot" in ed:
            r = float(ed["uv_rot"])
            if math.isfinite(r):
                struct.pack_into("<f", out, mp + 0x18, r)
        if "uv_offset" in ed and len(ed["uv_offset"]) == 2:
            tx, ty = float(ed["uv_offset"][0]), float(ed["uv_offset"][1])
            if math.isfinite(tx) and math.isfinite(ty):
                struct.pack_into("<2f", out, mp + 0x1C, tx, ty)
        if "light_set" in ed:
            ls = max(0, min(15, int(ed["light_set"])))
            struct.pack_into("<H", out, mp + 0x54, ls)
        tint = ed.get("tint")
        bright = float(ed.get("brightness", 1.0))
        alpha = float(ed.get("alpha", 1.0))
        if tint and len(tint) >= 3:
            mr = (float(tint[0]) / 255.0) * bright
            mg = (float(tint[1]) / 255.0) * bright
            mb = (float(tint[2]) / 255.0) * bright
            vbo_tints[target["index"]] = (mr, mg, mb, alpha)
        elif abs(bright - 1.0) > 1e-4 or abs(alpha - 1.0) > 1e-4:
            vbo_tints[target["index"]] = (bright, bright, bright, alpha)
        raw_uv_verts = ed.get("uv_verts") or []
        if raw_uv_verts:
            parsed = []
            for item in raw_uv_verts:
                if isinstance(item, dict) and len(item.get("orig", [])) == 2 and len(item.get("delta", [])) == 2:
                    ou, ov = float(item["orig"][0]), float(item["orig"][1])
                    du, dv = float(item["delta"][0]), float(item["delta"][1])
                    if all(math.isfinite(x) for x in (ou, ov, du, dv)) and (abs(du) > 1e-5 or abs(dv) > 1e-5):
                        parsed.append((ou, ov, du, dv))
            if parsed:
                uv_edits[target["index"]] = parsed

    _patch_vbo_colors(bch, out, vbo_tints)
    _patch_vbo_uvs(bch, out, uv_edits)
    if len(out) != len(bch):
        raise ValueError("internal error: BCH material patch changed file size")
    return bytes(out)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("bch", type=Path)
    ap.add_argument("--edits", type=Path, help="JSON file with material edit dicts")
    ap.add_argument("--out", type=Path, help="Output patched BCH path")
    args = ap.parse_args()
    raw = args.bch.read_bytes()
    if not args.edits:
        print(json.dumps(read_materials(raw), indent=2))
        return 0
    edits = json.loads(args.edits.read_text(encoding="utf-8"))
    if isinstance(edits, dict):
        edits = edits.get("materials") or []
    patched = patch_materials(raw, edits)
    out_path = args.out or args.bch
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_bytes(patched)
    print(f"wrote {out_path} ({len(patched)} bytes, {len(edits)} material edit(s))")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
