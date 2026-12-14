#!/usr/bin/env python3
"""Read and patch scene lights in a BCH file in place (same file size).

H3DLight entries live in the BCH `Lights` dictionary (index 5 in the H3D header,
offset `hdr_off + 5 * 12`). Each fragment light record has fixed-size fields:
  +0x00  u32   Name pointer (in Strings section)
  +0x1C  3*f32 TransformTranslation (point/spot light position)
  +0x28  u8    H3DLightType (0x09 = FragmentDir, 0x0A = FragmentPoint, 0x0B = FragmentSpot)
  +0x29  u8    Enabled (0 / 1)
  +0x30  4*u8  AmbientColor  (R, G, B, A)
  +0x34  4*u8  DiffuseColor  (R, G, B, A)
  +0x40  3*f32 Direction     (unit vector)

Because all edited fields are fixed-size value types inside the Contents section,
patching never shifts any pointer or changes the BCH file size.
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

LIGHTS_DICT_OFFSET = 5 * 12  # H3D dict #5 = Lights


def _light_ptrs(bch: bytes) -> tuple[bytes, list[int]]:
    parser = BchParser(bch)
    rel = parser._relocated()
    dict_off = parser.hdr_off + LIGHTS_DICT_OFFSET
    if dict_off + 12 > len(rel):
        return rel, []
    ptr, count, _ = struct.unpack_from("<3I", rel, dict_off)
    if count <= 0 or count > 256 or ptr + count * 4 > len(rel):
        return rel, []
    return rel, list(struct.unpack_from(f"<{count}I", rel, ptr))


def _read_cstr(buf: bytes, off: int) -> str:
    if off <= 0 or off >= len(buf):
        return ""
    end = buf.find(b"\0", off)
    if end < 0:
        return ""
    return buf[off:end].decode("latin1", errors="replace")


def read_lights(bch: bytes) -> list[dict]:
    rel, ptrs = _light_ptrs(bch)
    out: list[dict] = []
    for i, lp in enumerate(ptrs):
        if lp + 0x4C > len(rel):
            continue
        name = _read_cstr(rel, struct.unpack_from("<I", rel, lp)[0])
        ltype = rel[lp + 0x28]
        enabled = rel[lp + 0x29] != 0
        pos = list(struct.unpack_from("<3f", rel, lp + 0x1C))
        is_frag = (ltype & 0x08) != 0
        is_point = (ltype & 0x03) == 2
        if is_frag:
            amb = list(rel[lp + 0x30:lp + 0x33])
            dif = list(rel[lp + 0x34:lp + 0x37])
            direction = list(struct.unpack_from("<3f", rel, lp + 0x40))
        else:
            amb = [0, 0, 0]
            dif = [0, 0, 0]
            direction = [0.0, -1.0, 0.0]
        out.append({
            "index": i,
            "offset": lp,
            "name": name,
            "type": ltype,
            "is_fragment": is_frag,
            "is_point": is_point,
            "enabled": enabled,
            "ambient": amb,
            "diffuse": dif,
            "direction": direction,
            "position": pos,
        })
    return out


def _clamp_u8(v: float) -> int:
    return max(0, min(255, int(round(float(v)))))


def patch_lights(bch: bytes, edits: list[dict]) -> bytes:
    """Apply a list of light edit dicts to `bch` in place, returning same-size bytes."""
    lights = read_lights(bch)
    if not lights or not edits:
        return bch
    out = bytearray(bch)
    by_name = {l["name"]: l for l in lights if l["name"]}
    for ed in edits:
        target = None
        if ed.get("name") and ed["name"] in by_name:
            target = by_name[ed["name"]]
        elif "index" in ed:
            idx = int(ed["index"])
            if 0 <= idx < len(lights):
                target = lights[idx]
        if target is None or not target["is_fragment"]:
            continue
        lp = target["offset"]
        if "enabled" in ed:
            out[lp + 0x29] = 1 if ed["enabled"] else 0
        if "ambient" in ed and len(ed["ambient"]) >= 3:
            for c in range(3):
                out[lp + 0x30 + c] = _clamp_u8(ed["ambient"][c])
        if "diffuse" in ed and len(ed["diffuse"]) >= 3:
            for c in range(3):
                out[lp + 0x34 + c] = _clamp_u8(ed["diffuse"][c])
        if "direction" in ed and len(ed["direction"]) == 3:
            dx, dy, dz = (float(ed["direction"][0]), float(ed["direction"][1]), float(ed["direction"][2]))
            if all(math.isfinite(x) for x in (dx, dy, dz)):
                mag = math.sqrt(dx * dx + dy * dy + dz * dz)
                if mag > 1e-5:
                    struct.pack_into("<3f", out, lp + 0x40, dx / mag, dy / mag, dz / mag)
        if "position" in ed and len(ed["position"]) == 3:
            px, py, pz = (float(ed["position"][0]), float(ed["position"][1]), float(ed["position"][2]))
            if all(math.isfinite(x) for x in (px, py, pz)):
                struct.pack_into("<3f", out, lp + 0x1C, px, py, pz)
    if len(out) != len(bch):
        raise ValueError("internal error: BCH light patch changed file size")
    return bytes(out)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("bch", type=Path)
    ap.add_argument("--edits", type=Path, help="JSON file with a list of light edit dicts")
    ap.add_argument("--out", type=Path, help="Output patched BCH path")
    args = ap.parse_args()
    raw = args.bch.read_bytes()
    if not args.edits:
        print(json.dumps(read_lights(raw), indent=2))
        return 0
    edits = json.loads(args.edits.read_text(encoding="utf-8"))
    if isinstance(edits, dict):
        edits = edits.get("lights") or []
    patched = patch_lights(raw, edits)
    out_path = args.out or args.bch
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_bytes(patched)
    print(f"wrote {out_path} ({len(patched)} bytes, {len(edits)} light edit(s))")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
