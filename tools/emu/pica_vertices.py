#!/usr/bin/env python3
"""Decode the draws of a PICA command-list dump together with their vertex data and depth state.

    python -m tools.emu.pica_vertices out/emu/probe/<name> [--json draws.json]

Reads <dir>/ram_30000000.bin (linear RAM = FCRAM physical 0x20000000+) and <dir>/vram_1f000000.bin (VRAM =
physical 0x18000000+). For every draw (0x22E / 0x22F) it records the register state the draw ran with:
  0x100  colour operation (bits 8-9: blend mode 0 = logic op, 1 = blend); 0x101 blend function (RGB / alpha equation
         and the four factors, 4 bits each from bit 16: src rgb, dst rgb, src a, dst a; 4 = SRC_ALPHA, 5 = 1-SRC_ALPHA, 1 = ONE)
  0x107  depth/colour mask: bit 0 depth test, bits 4-6 depth function, bits 8-11 colour mask, bit 12 depth write
  0x085  texture unit 0 address (physical >> 3)
  0x200  attribute buffers base (physical >> 3); 0x201/0x202 attribute formats; 0x203 + 3i buffer i config;
  0x227  index buffer offset (bit 31: u16 indices); 0x228 count; 0x22A first vertex (non-indexed)
and decodes each vertex's attributes as floats.
"""
from __future__ import annotations

import argparse
import json
import struct
from pathlib import Path

TYPES = {0: ("b", 1), 1: ("B", 1), 2: ("h", 2), 3: ("f", 4)}


class Memory:
    def __init__(self, folder: Path):
        self.fcram = (folder / "ram_30000000.bin").read_bytes()
        vram = folder / "vram_1f000000.bin"
        self.vram = vram.read_bytes() if vram.exists() else b""

    def read(self, phys: int, n: int) -> bytes | None:
        if 0x20000000 <= phys < 0x20000000 + len(self.fcram):
            o = phys - 0x20000000
            return self.fcram[o:o + n]
        if 0x18000000 <= phys < 0x18000000 + len(self.vram):
            o = phys - 0x18000000
            return self.vram[o:o + n]
        return None


def commands(data: bytes):
    """(register, value) pairs of every plausible command, in order, with a list break marker (None)."""
    words = struct.unpack(f"<{len(data) // 4}I", data[:len(data) // 4 * 4])
    n = len(words)
    i, last = 0, -10
    while i + 1 < n:
        hdr = words[i + 1]
        reg, mask, extra = hdr & 0xFFFF, (hdr >> 16) & 0xF, (hdr >> 20) & 0xFF
        if not (reg < 0x300 and mask and (hdr >> 28) & 7 == 0 and i + 2 + extra <= n):
            i += 1
            continue
        if i - last > 64:
            yield None, None, i
        last = i
        params = [words[i]] + list(words[i + 2:i + 2 + extra])
        seq = hdr >> 31
        for k, p in enumerate(params):
            yield (reg + k if seq else reg), p, i
        i += 2 + extra + (extra & 1)


def vertices(mem: Memory, regs: dict, count: int, indexed: bool) -> list[list[list[float]]] | None:
    base = regs.get(0x200, 0) * 8
    fmt = regs.get(0x201, 0) | (regs.get(0x202, 0) & 0xFFFF) << 32
    nattr = ((regs.get(0x202, 0) >> 28) & 0xF) + 1
    attr_fmt = [((fmt >> (4 * a)) & 3, ((fmt >> (4 * a + 2)) & 3) + 1) for a in range(nattr)]
    buffers = []
    for b in range(12):
        off = regs.get(0x203 + 3 * b)
        c1, c2 = regs.get(0x204 + 3 * b, 0), regs.get(0x205 + 3 * b, 0)
        ncomp = (c2 >> 28) & 0xF
        if off is None or ncomp == 0:
            continue
        comps = [((c1 | (c2 & 0xFFFF) << 32) >> (4 * k)) & 0xF for k in range(ncomp)]
        buffers.append((base + off, (c2 >> 16) & 0xFF, comps))
    if not buffers:
        return None
    if indexed:
        ib = regs.get(0x227, 0)
        size = 2 if ib >> 31 else 1
        raw = mem.read(base + (ib & 0x0FFFFFFF), count * size)
        if raw is None or len(raw) < count * size:
            return None
        idx = list(struct.unpack(f"<{count}{'H' if size == 2 else 'B'}", raw))
    else:
        first = regs.get(0x22A, 0)
        idx = list(range(first, first + count))
    out = []
    for v in sorted(set(idx))[:4096]:
        attrs: dict[int, list[float]] = {}
        for addr, stride, comps in buffers:
            pos = addr + v * stride
            for c in comps:
                if c >= 12:               # padding: 4, 8, 12 or 16 bytes
                    pos += (c - 11) * 4
                    continue
                t, n = attr_fmt[c] if c < len(attr_fmt) else (3, 4)
                f, s = TYPES[t]
                align = s
                pos = (pos + align - 1) // align * align
                raw = mem.read(pos, n * s)
                if raw is None or len(raw) < n * s:
                    return None
                attrs[c] = list(struct.unpack(f"<{n}{f}", raw))
                pos += n * s
        out.append([attrs.get(a, []) for a in range(nattr)])
    return out


def decode(folder: Path) -> list[dict]:
    mem = Memory(folder)
    regs: dict[int, int] = {}
    uniforms: dict[int, tuple] = {}
    uni_index, uni_f32, pending = 0, True, []
    draws = []
    for reg, val, at in commands(mem.fcram):
        if reg is None:
            regs, uniforms, pending = {}, {}, []
            continue
        regs[reg] = val
        if reg == 0x2C0:
            uni_index, uni_f32, pending = val & 0xFF, bool(val >> 31), []
        elif 0x2C1 <= reg <= 0x2C8 and uni_f32:
            pending.append(val)
            if len(pending) == 4:
                w, z, y, x = (struct.unpack("<f", struct.pack("<I", p))[0] for p in pending)
                uniforms[uni_index] = (x, y, z, w)
                uni_index, pending = uni_index + 1, []
        elif reg in (0x22E, 0x22F):
            count = regs.get(0x228, 0)
            dm = regs.get(0x107, 0)
            draws.append({
                "at": hex(0x30000000 + 4 * at), "count": count, "indexed": reg == 0x22F,
                "depth_test": dm & 1, "depth_func": (dm >> 4) & 7, "depth_write": (dm >> 12) & 1,
                "colour_op": hex(regs.get(0x100, 0)), "blend": hex(regs.get(0x101, 0)),
                "blend_factors": [(regs.get(0x101, 0) >> (16 + 4 * k)) & 0xF for k in range(4)],
                "tex0": hex(regs.get(0x85, 0) * 8), "tex0_size": [regs.get(0x82, 0) >> 16, regs.get(0x82, 0) & 0xFFFF],
                "uniforms": {k: v for k, v in uniforms.items() if k < 8},
                "vertices": vertices(mem, regs, count, reg == 0x22F) if count <= 6000 else None,
            })
    return draws


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("folder")
    ap.add_argument("--json", default=None)
    a = ap.parse_args()
    draws = decode(Path(a.folder))
    for d in draws:
        v = d["vertices"]
        z = sorted({round(x[0][2], 3) for x in v if x and len(x[0]) > 2}) if v else None
        print(d["at"], d["count"], "idx" if d["indexed"] else "arr", f"depth t{d['depth_test']} f{d['depth_func']} w{d['depth_write']}",
              d["tex0"], d["tex0_size"], "z:", (z[:8] if z else z), "nverts:", len(v) if v else v)
    if a.json:
        Path(a.json).write_text(json.dumps(draws, indent=0), encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
