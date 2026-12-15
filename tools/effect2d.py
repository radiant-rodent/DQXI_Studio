#!/usr/bin/env python3
"""Custom 2D effect sheets: your own picture for a light / effect kind (rays, glow, lamp light, mist ...).

A level2d +0x178 effect record names a sprite by stem (res_model2d id: g0850 = light rays) plus a sheet letter
(variant): the game opens 2d/model/<stem><letter>.pack, which holds <stem><letter>.bch (the picture) and <stem>.bspa
(the animation: frames, offsets, fades). A new letter therefore makes a new sheet without growing any table:

    python -m tools.effect2d new --stem g0850 --png my_rays.png [--from g0850a] [--speed 1.5] [--alpha 0.8]

copies the base pack, renames its picture member and the texture inside it, re-encodes the PNG into the base
texture's size and format (ETC1A4 for g0850: lossy), optionally retimes (--speed > 1 = faster) or dims
(--alpha) the animation, and writes
    editor_projects/effects2d/<sheet>.pack                       staged as mod/romfs/2d/model/<sheet>.pack on save
    game_data/packs/2d/model/<sheet>/                            the members, like the retail packs
    game_assets/textures/2d_sprites/<sheet>.png                  the editor's preview picture
    editor_projects/effects2d.json                               registry {sheet: {stem, base, png, speed, alpha}}
and refreshes game_assets/maps/sprites2d.json so the Level Editor animates the new sheet.

Pack member names are looked up by a 64-bit FNV-1 hash of the name (checked against the retail packs); the
header word +0x14 is the CRC-32 of the pack from +0x18. New RomFS files load through Azahar's LayeredFS (new map
packs are emulator-proven, docs/reference/NEW_IDS.md); a real 3DS with Luma is not checked.

    python -m tools.effect2d stage --mod mod          copy every registered sheet into the mod
    python -m tools.effect2d list
"""
from __future__ import annotations

import argparse
import json
import struct
import sys
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

RETAIL = ROOT / "game_data" / "romfs" / "2d" / "model"
MODELS = ROOT / "game_data" / "packs" / "2d" / "model"
SPRITES = ROOT / "game_assets" / "textures" / "2d_sprites"
OUT = ROOT / "editor_projects" / "effects2d"
REGISTRY = ROOT / "editor_projects" / "effects2d.json"


def fnv1_64(name: str) -> int:
    h = 0xCBF29CE484222325
    for c in name.encode():
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
        h ^= c
    return h


def registry() -> dict:
    return json.loads(REGISTRY.read_text(encoding="utf-8")) if REGISTRY.is_file() else {}


def free_sheet(stem: str) -> str:
    taken = set(registry())
    for letter in "abcdefghijklmnopqrstuvwxyz":
        name = stem + letter
        if not (RETAIL / f"{name}.pack").is_file() and name not in taken:
            return name
    raise SystemExit(f"no free sheet letter left for {stem}")


def build_pack(base: bytes, members: list[tuple[str, bytes]]) -> bytes:
    """A PACK of the base pack's layout (alignment, flags) with these members, hashes and CRC recomputed."""
    from tools.pack import Pack

    p = Pack.parse(base)
    if len(p.entries) != len(members):
        raise SystemExit("member count differs from the base pack")
    hashes = b""
    for e, (name, data) in zip(p.entries, members):
        raw = bytearray(e.raw_header)
        field = raw[8:]
        enc = name.encode()
        if len(enc) >= len(field):
            raise SystemExit(f"member name {name} too long for the entry header")
        raw[8:] = enc + bytes(len(field) - len(enc))
        e.raw_header = bytes(raw)
        e.name = name
        e.data = data
        hashes += struct.pack("<Q", fnv1_64(name))
    p.hashes = hashes
    p.raw = b""   # forces a fresh layout
    p.orig = b""
    out = bytearray(p._build_relayout())
    struct.pack_into("<I", out, 0x14, zlib.crc32(bytes(out[0x18:])) & 0xFFFFFFFF)
    return bytes(out)


def retime(bspa: bytes, speed: float, alpha: float) -> bytes:
    """Scales every key time and loop length by 1/speed and every alpha key by `alpha`, in place."""
    from tools.map2d import _bspa_arr

    d = bytearray(bspa)
    t = lambda v: max(0, round(v / speed))  # noqa: E731
    n, a = _bspa_arr(d, 0x2C)
    for i in range(n):
        A = a + 28 * i
        for off in (8, 0x10):
            struct.pack_into("<I", d, A + off, max(1, t(struct.unpack_from("<I", d, A + off)[0])))
        nl, la = _bspa_arr(d, A)
        for j in range(nl):
            L = la + 68 * j
            for off, size in ((0x00, 24), (0x08, 12), (0x10, 12), (0x18, 8), (0x20, 12)):
                k, at = _bspa_arr(d, L + off)
                for e in range(k):
                    struct.pack_into("<I", d, at + size * e, t(struct.unpack_from("<I", d, at + size * e)[0]))
                    if off == 0x20:
                        v = struct.unpack_from("<f", d, at + size * e + 8)[0]
                        struct.pack_into("<f", d, at + size * e + 8, min(1.0, max(0.0, v * alpha)))
    return bytes(d)


def new_sheet(stem: str, png: Path, base: str | None = None, speed: float = 1.0, alpha: float = 1.0) -> dict:
    from PIL import Image

    from tools.bch_texture_patch import replace_texture, texture_infos
    from tools.pack import Pack

    base = base or stem + "a"
    base_pack = RETAIL / f"{base}.pack"
    if not base_pack.is_file():
        raise SystemExit(f"no retail sheet {base}")
    name = free_sheet(stem)
    p = Pack.parse(base_pack.read_bytes())
    bch_entry = next(e for e in p.entries if e.name.endswith(".bch"))
    bspa_entry = next(e for e in p.entries if e.name.endswith(".bspa"))
    bch = bytearray(bch_entry.data)
    # the model / texture name inside the BCH (same length: <stem><letter>)
    old = base.encode()
    if bch.count(old) == 0:
        raise SystemExit(f"{base}.bch does not name itself")
    bch = bytearray(bytes(bch).replace(old + b"\0", name.encode() + b"\0"))
    info = next(t for t in texture_infos(bytes(bch)) if t["name"] == name)
    img = Image.open(png).convert("RGBA")
    if img.size != (info["width"], info["height"]):
        img = img.resize((info["width"], info["height"]), Image.Resampling.NEAREST)
    OUT.mkdir(parents=True, exist_ok=True)
    fitted = OUT / f"{name}.png"
    img.save(fitted)
    bch = replace_texture(bytes(bch), name, fitted)
    bspa = bspa_entry.data if speed == 1.0 and alpha == 1.0 else retime(bspa_entry.data, speed, alpha)
    members = [(f"{name}.bch" if e is bch_entry else e.name, bch if e is bch_entry else bspa) for e in p.entries]
    built = build_pack(base_pack.read_bytes(), members)
    (OUT / f"{name}.pack").write_bytes(built)
    # mirrors of the retail layout for the exporters and the editor
    folder = MODELS / name
    folder.mkdir(parents=True, exist_ok=True)
    (folder / f"{name}.bch").write_bytes(bch)
    (folder / bspa_entry.name).write_bytes(bspa)
    img.save(SPRITES / f"{name}.png")
    reg = registry()
    reg[name] = {"stem": stem, "base": base, "png": str(png), "speed": speed, "alpha": alpha, "bspa_custom": bspa != bspa_entry.data}
    REGISTRY.write_text(json.dumps(reg, indent=1), encoding="utf-8")
    refresh_sprites2d()
    return {"sheet": name, "variant": ord(name[-1]) - ord("a"), "pack": str(OUT / f"{name}.pack"), "texture": info["format"] if "format" in info else ""}


def refresh_sprites2d() -> None:
    """sprites2d.json with the custom sheets' animations under their own names (a retimed .bspa differs from the
    stem's)."""
    from tools import map2d

    path = map2d.SCENES / "sprites2d.json"
    doc = json.loads(path.read_text(encoding="utf-8")) if path.is_file() else {"format": "DQXI_SPRITES2D"}
    anims = doc.get("anims") or map2d.sprite_anims()
    # stems only: drop custom sheet entries (a stem + letter with no retail pack), current or archived
    stems = {k: v for k, v in anims.items()
             if not (k[-1:].isalpha() and k[:-1] in anims and not (RETAIL / f"{k}.pack").is_file())}
    for name, entry in registry().items():
        bspa = next((MODELS / name).glob("*.bspa"), None)
        if bspa is not None and entry.get("bspa_custom"):
            parsed = map2d.parse_bspa(bspa.read_bytes())
            base = stems.get(entry["stem"]) or []
            # keep the blend modes worked out for the stem's sheets
            for a, b in zip(parsed, base):
                for la, lb in zip(a["layers"], b["layers"]):
                    la["add"] = lb["add"]
            stems[name] = parsed
    doc["anims"] = stems
    path.write_text(json.dumps(doc, separators=(",", ":")), encoding="utf-8")


def stage(mod: Path, only: list[str] | None = None) -> list[str]:
    out = []
    for name in registry():
        if only is not None and name not in only:
            continue
        src = OUT / f"{name}.pack"
        if src.is_file():
            dst = mod / "romfs" / "2d" / "model" / f"{name}.pack"
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_bytes(src.read_bytes())
            out.append(str(dst))
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    n = sub.add_parser("new")
    n.add_argument("--stem", required=True)
    n.add_argument("--png", required=True)
    n.add_argument("--from", dest="base", default=None)
    n.add_argument("--speed", type=float, default=1.0)
    n.add_argument("--alpha", type=float, default=1.0)
    s = sub.add_parser("stage")
    s.add_argument("--mod", default=str(ROOT / "mod"))
    sub.add_parser("list")
    a = ap.parse_args()
    if a.cmd == "new":
        print(json.dumps(new_sheet(a.stem, Path(a.png), a.base, a.speed, a.alpha)))
    elif a.cmd == "stage":
        print(json.dumps(stage(Path(a.mod))))
    else:
        print(json.dumps(registry(), indent=1))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
