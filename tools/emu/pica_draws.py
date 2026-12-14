"""Decode PICA command lists in a RAM dump into draws with their vertex-shader float uniforms.

    python -m tools.emu.pica_draws out/emu/probe/battle_m10/ram_30000000.bin [--counts 1062,330] [--json out.json]

A command is [param][header]: header bits 0-15 register, 16-19 byte mask, 20-27 extra params, 31 consecutive.
Float uniforms: 0x2C0 = index (bits 0-7) | f32 mode (bit 31), then 0x2C1 data words; in f32 mode every 4 words are
one vec4 written w, z, y, x. Draw: 0x22F (indexed) / 0x22E, index count in 0x228. Uniform values persist across
draws inside one list, so each draw gets the state of every uniform written so far in that list.
"""
from __future__ import annotations

import argparse
import json
import struct
from collections import defaultdict


def parse(data: bytes, base: int = 0x30000000):
    words = struct.unpack(f"<{len(data) // 4}I", data[:len(data) // 4 * 4])
    n = len(words)
    draws = []
    i = 0
    state: dict[int, tuple] = {}          # uniform index -> (x, y, z, w)
    uni_index, uni_f32, pending = 0, True, []
    count = 0
    last_cmd = -10
    while i + 1 < n:
        hdr = words[i + 1]
        reg, mask, extra = hdr & 0xFFFF, (hdr >> 16) & 0xF, (hdr >> 20) & 0xFF
        if not (reg < 0x300 and mask and (hdr >> 28) & 7 == 0 and i + 2 + extra <= n):
            i += 1
            continue
        if i - last_cmd > 64:                 # a new command list: forget the uniform state
            state, pending = {}, []
        last_cmd = i
        params = [words[i]] + list(words[i + 2:i + 2 + extra])
        seq = hdr >> 31
        for k, p in enumerate(params):
            r = reg + k if seq else reg
            if r == 0x2C0:
                uni_index, uni_f32, pending = p & 0xFF, bool(p >> 31), []
            elif 0x2C1 <= r <= 0x2C8 and uni_f32:
                pending.append(p)
                if len(pending) == 4:
                    w, z, y, x = (struct.unpack("<f", struct.pack("<I", v))[0] for v in pending)
                    state[uni_index] = (x, y, z, w)
                    uni_index, pending = uni_index + 1, []
            elif r == 0x228:
                count = p
            elif r in (0x22E, 0x22F):
                draws.append({"addr": hex(base + 4 * i), "count": count, "uniforms": dict(state)})
        i += 2 + extra + (extra & 1)
    return draws


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("dump")
    ap.add_argument("--counts", default="", help="only draws with these index counts")
    ap.add_argument("--json", default=None)
    a = ap.parse_args()
    draws = parse(open(a.dump, "rb").read())
    by = defaultdict(int)
    for d in draws:
        by[d["count"]] += 1
    print(len(draws), "draws; most common index counts:", sorted(by.items(), key=lambda t: -t[1])[:30])
    if a.counts:
        want = {int(c) for c in a.counts.split(",")}
        draws = [d for d in draws if d["count"] in want]
        print(len(draws), "matching draws")
    if a.json:
        with open(a.json, "w") as f:
            json.dump([{**d, "uniforms": {str(k): v for k, v in d["uniforms"].items()}} for d in draws], f)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
