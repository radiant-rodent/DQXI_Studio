"""Read the fragment lights the game really sets, from the PICA command buffers in linear RAM.

    python -m tools.emu.light_probe [--name light_heliodor] [--save user_heliodor]

Loads the save, walks out of the church into the town, dumps linear RAM (0x30000000) and decodes every
command-list write to the light registers (0x140 + 16 n: specular0, specular1, diffuse, ambient, direction;
0x1C0 global ambient). The register colours are 8-bit values already multiplied by the material colours;
directions are view-space vectors towards the light. Prints each distinct light block with its count and
writes out/emu/probe/<name>/lights.json. Used to check the light the monster preview uses (docs/reference/ASSETS.md).
"""
from __future__ import annotations

import argparse
import collections
import json
import struct

from tools.emu.level_probe import OUT, build_mod, run_probe

LINEAR = (0x30000000, 0x38000000)


def decode_lights(data: bytes) -> collections.Counter:
    """Distinct light register blocks in a RAM image: tuple of (name, value) -> count."""
    def colour(v):
        return ((v >> 20) & 0x3FF, (v >> 10) & 0x3FF, v & 0x3FF)

    def f16(h):
        return round(struct.unpack("<e", struct.pack("<H", h & 0xFFFF))[0], 3)

    names = {0: "spec0", 1: "spec1", 2: "diffuse", 3: "ambient"}
    words = struct.unpack(f"<{len(data) // 4}I", data[:len(data) // 4 * 4])
    found: collections.Counter = collections.Counter()
    i, n = 0, len(words)
    while i + 1 < n:
        hdr = words[i + 1]
        reg, mask, extra = hdr & 0xFFFF, (hdr >> 16) & 0xF, (hdr >> 20) & 0xFF
        if 0x140 <= reg <= 0x1C0 and mask == 0xF and extra < 16 and (hdr >> 28) & 7 == 0:
            params = [words[i]] + list(words[i + 2:i + 2 + extra])
            block = []
            for k, p in enumerate(params):
                r = reg + k if hdr >> 31 else reg
                if r == 0x1C0:
                    block.append(("global_ambient", colour(p)))
                elif r < 0x1C0:
                    light, off = divmod(r - 0x140, 16)
                    if off in names:
                        block.append((f"L{light}.{names[off]}", colour(p)))
                    elif off == 4:
                        block.append((f"L{light}.xy", (f16(p), f16(p >> 16))))
                    elif off == 5:
                        block.append((f"L{light}.z", f16(p)))
            # a real light setup writes colours and the direction together
            keys = {k.split(".")[-1] for k, _ in block}
            if {"diffuse", "ambient", "xy"} <= keys:
                found[tuple(block)] += 1
            i += 2 + extra + (extra & 1)
            continue
        i += 1
    return found


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--name", default="light_heliodor")
    ap.add_argument("--save", default="user_heliodor")
    ap.add_argument("--turn", default="", help="hold this button (L or R) for 60 frames before the dump: rotates "
                    "the field camera, to see whether the light direction follows it")
    args = ap.parse_args()
    out = OUT / args.name
    result: dict = {}

    def hook(run, stage):
        if stage != f"act{len(actions) - 1}":
            return
        chunks = []
        for a in range(LINEAR[0], LINEAR[1], 0x10000):
            chunks.append(run.emu.read(a, 0x10000) or bytes(0x10000))
        found = decode_lights(b"".join(chunks))
        result["lights"] = [{"count": c, "block": [[k, v] for k, v in b]} for b, c in found.most_common()]

    # leave the church: clear windows, then walk down and out of the door
    actions = [("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 1.0), ("WALK:D", 4, 1.0), ("WALK:D", 4, 6.0), ("B", 4, 2.0)]
    if args.turn:
        actions.append((args.turn, 60, 2.0))
    report = run_probe(args.name, build_mod(args.name, {}), attempts=1, save=args.save, actions=actions, hook=hook)
    report.update(result)
    out.mkdir(parents=True, exist_ok=True)
    (out / "lights.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
    for entry in result.get("lights", [])[:20]:
        print(entry["count"], entry["block"])
    print({k: report.get(k) for k in ("ok", "crash", "screenshot")}, report.get("action_shots", [])[-1:])
    return 0 if result.get("lights") else 1


if __name__ == "__main__":
    raise SystemExit(main())
