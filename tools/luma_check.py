#!/usr/bin/env python3
"""Will a code.bin survive Luma3DS's own code patching on a real 3DS / 2DS?

    python -m tools.luma_check [CODE.bin ...]     # default: mod/code/code.bin

When a LayeredFS mod (``luma/titles/<id>/romfs``) is active, Luma's loader (sysmodules/loader/source/patcher.c,
``patchLayeredFs``) writes into the game's code *after* applying code.bin / code.ips:

* its RomFS redirection payload (romfsredir.s, 0x114 bytes) at the end of ``.text`` (0x72403C) when the page
  padding holds it; 0x200 bytes are kept free for later Luma versions;
* the mod path ("lf:/luma/titles/<id>/romfs", 39 bytes) at the end of ``.rodata`` (0x79AA18);
* a branch to the payload in the first word of fsOpenFileDirectly and fsTryOpenFile, found by byte patterns.

Azahar's LayeredFS writes none of this, so emulator runs cannot see a collision. A code cave in those areas works
in Azahar and crashes a console (found in the translation project, 2026-10-28: its autofit cave at 0x724040 was
overwritten and a real 3DS crashed after the title screen). Ported from that project's ``dq11tool/luma.py``.
``simulate`` writes the same areas so an emulator run can boot the code as Luma leaves it.
"""
from __future__ import annotations

import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BASE = 0x100000
PAYLOAD_SIZE = 0x114          # romfsredir.s (Luma3DS master, 2026-10-28): 69 words
PAYLOAD_RESERVE = 0x200       # kept free for a bigger payload in later Luma versions
PATH_SIZE = 39                # "lf:" + "/luma/titles/0004000000199200/romfs" + NUL
RETAIL_CODE = ROOT / "original" / "exefs" / "code.decompressed.bin"
EXHEADER = ROOT / "original" / "exheader.bin"


def segments(exheader: bytes) -> list[tuple[int, int, int]]:
    """[(address, pages, size)] of .text, .rodata, .data (exheader code set info)."""
    return [struct.unpack_from("<III", exheader, 0x10 + i * 0x10) for i in range(3)]


def _func_start(code: bytes, pos: int) -> int | None:
    while pos >= 4:
        pos -= 4
        if code[pos + 2:pos + 4] == b"\x2d\xe9":          # push {...}
            return pos
    return None


def hook_sites(code: bytes, exheader: bytes) -> dict[str, int]:
    """File offsets of the fs functions Luma's findLayeredFsSymbols finds (same patterns)."""
    size = segments(exheader)[0][2]
    w = struct.unpack_from(f"<{size // 4}I", code, 0)
    n = len(w)
    found: dict[str, int] = {}
    for i, v in enumerate(w):
        name = None
        if v == 0xE5970010 and i + 2 < n and w[i + 1] == 0xE1CD20D8 and (w[i + 2] & 0xFFFFFF) == 0x008D0000:
            name = "fsMountArchive"
        elif v == 0xE24DD028 and i + 3 < n and w[i + 1:i + 4] == (0xE1A04000, 0xE59F60A8, 0xE3A0C001):
            name = "fsMountArchive"
        elif v == 0xE2844001 and i + 2 < n and w[i + 1] == 0xE3540020 and w[i + 2] == 0x3AFFFFF0:
            name = "fsUnmountArchive"
        elif v == 0xE353003A and i + 2 < n and (w[i + 1] & 0xFFFFFF0F) == 0x0A000009 \
                and (w[i + 2] & 0xFFFF0FF0) == 0xE1A00400:
            name = "fsUnmountArchive"
        elif v == 0xE3500008 and i + 2 < n and (w[i + 1] & 0xFFF00FF0) == 0xE1800400 \
                and (w[i + 2] & 0xFFF00FF0) == 0xE1800FC0:
            name = "fsRegisterArchive"
        elif v == 0xE351003A and i + 0xF < n and w[i + 1] == 0x1AFFFFFC and w[i + 0xD] == 0xE590C000 \
                and w[i + 0xF] == 0xE12FFF3C:
            name = "fsTryOpenFile"
        elif v == 0x08030204:
            name = "fsOpenFileDirectly"
        if name and name not in found:
            f = _func_start(code, i * 4)
            if f is not None:
                found[name] = f
                if len(found) == 5:
                    break
    return found


def regions(exheader: bytes) -> list[tuple[int, int, str]]:
    """[(start, end, what)] addresses Luma overwrites (payload incl. reserve, path)."""
    (ta, _tp, ts), (ra, _rp, rs), (da, _dp, ds) = segments(exheader)
    rnd = lambda x: (x + 0xFFF) & ~0xFFF                   # noqa: E731
    if rnd(ts) - ts < PAYLOAD_SIZE:
        raise ValueError("Luma would place its LayeredFS payload over a game function (not modelled)")
    out = [(ta + ts, min(ta + rnd(ts), ta + ts + PAYLOAD_RESERVE), "Luma LayeredFS payload")]
    if rnd(rs) - rs >= PATH_SIZE:
        out.append((ra + rs, ra + rs + PATH_SIZE, "Luma LayeredFS path"))
    elif rnd(ds) - ds >= PATH_SIZE:
        out.append((da + ds, da + ds + PATH_SIZE, "Luma LayeredFS path"))
    else:
        raise ValueError("Luma would place its LayeredFS path over a game function (not modelled)")
    return out


def check(code: bytes, original: bytes | None = None, exheader: bytes | None = None) -> list[str]:
    """Problems if Luma's LayeredFS patching would overwrite or break anything changed in ``code``
    (original: the retail decompressed code). Empty list = safe."""
    original = original if original is not None else RETAIL_CODE.read_bytes()
    exheader = exheader if exheader is not None else EXHEADER.read_bytes()
    if len(code) != len(original):
        return [f"code.bin is {len(code):#x} bytes, the game's code {len(original):#x}"]
    problems = []
    for start, end, what in regions(exheader):
        a, b = start - BASE, end - BASE
        diff = [i for i in range(a, b) if code[i] != original[i]]
        if diff:
            problems.append(f"{what} {start:#x}-{end:#x} overwrites changed code at "
                            f"{BASE + diff[0]:#x}..{BASE + diff[-1]:#x} ({len(diff)} bytes)")
    mine, theirs = hook_sites(code, exheader), hook_sites(original, exheader)
    if mine != theirs:
        problems.append(f"Luma finds other fs functions than in the original game: {mine} vs {theirs}")
    for name in ("fsOpenFileDirectly", "fsTryOpenFile"):
        if name not in theirs:
            problems.append(f"Luma finds no {name}: LayeredFS would not load")
            continue
        o = theirs[name]
        if code[o:o + 4] != original[o:o + 4]:
            problems.append(f"Luma hooks {name} at {BASE + o:#x}, which this code.bin changed")
    return problems


def simulate(code: bytes, exheader: bytes | None = None) -> bytes:
    """code.bin as Luma leaves it, for an emulator (whose own LayeredFS does the redirection): the payload
    area filled with undefined instructions (any use crashes at once) and the path written. No fs hooks."""
    exheader = exheader if exheader is not None else EXHEADER.read_bytes()
    out = bytearray(code)
    (start, _e, _w), (pstart, _pe, _pw) = regions(exheader)
    a = start - BASE
    out[a:a + PAYLOAD_SIZE] = b"\xf0\x00\xf0\xe7" * (PAYLOAD_SIZE // 4)      # udf #0x0f
    p = pstart - BASE
    out[p:p + PATH_SIZE] = b"lf:/luma/titles/0004000000199200/romfs\0"[:PATH_SIZE]
    return bytes(out)


def main(argv: list[str]) -> int:
    paths = [Path(a) for a in argv] or [ROOT / "mod" / "code" / "code.bin"]
    bad = 0
    for p in paths:
        if not p.is_file():
            print(f"{p}: missing")
            bad += 1
            continue
        problems = check(p.read_bytes())
        print(f"{p}: " + ("safe for Luma's LayeredFS" if not problems else "\n  ".join(["UNSAFE"] + problems)))
        bad += bool(problems)
    return 1 if bad else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
