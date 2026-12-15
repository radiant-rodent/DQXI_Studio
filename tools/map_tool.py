#!/usr/bin/env python3
"""Decode DQXI level packs into an editable scene description.

The game stores a level as:

  level3d/<id>.pack  -> level3d.bxon   (CLevel3DBin: scene/collision data)
  3d/bg/<id>.pack    -> <id>.bch       (environment mesh)
  level2d/<id>.pack  -> level2d.bxon   (2D map/minimap data)

The BXON schema is not stored in the file.  ``bxon_struct`` recovers the object
graph; this tool additionally identifies the fixed-size placement records that
carry a position, scale/rotation and a type/hash.  It writes a stable JSON scene
that an editor can load, and a patch command that writes edited floats back into
the original BXON without changing its size or pointer graph.

Usage:
    python tools/map_tool.py list
    python tools/map_tool.py export --limit 10
    python tools/map_tool.py export --all
    python tools/map_tool.py patch PROJECT.json
"""
from __future__ import annotations

import argparse
import json
import math
import re
import struct
import sys
import time
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT))

from tools.bxon_struct import StructDecoder

DATA_DIR = PROJECT_ROOT / "game_data"
OUT_DIR = PROJECT_ROOT / "game_assets" / "maps"


def f32(data: bytes, off: int) -> float:
    return struct.unpack_from("<f", data, off)[0]


def u32(data: bytes, off: int) -> int:
    return struct.unpack_from("<I", data, off)[0]


def plausible(v: float) -> bool:
    return math.isfinite(v) and abs(v) < 1e7


_GLITTER: list[int] | None = None


def _glitter_item(row: int) -> int:
    """fieldcmn/glitter_drop_param: u16 item id per 4-byte row (0xFFFF = drawn from the area's material table)."""
    global _GLITTER
    if _GLITTER is None:
        try:
            raw = (DATA_DIR / "packs" / "fieldcmn" / "glitter_drop_param.bxon").read_bytes()
            _GLITTER = [int.from_bytes(raw[0x2C + 4 * i:0x2E + 4 * i], "little") for i in range(u32(raw, 0x20))]
        except OSError:
            _GLITTER = []
    return _GLITTER[row] if row < len(_GLITTER) else 0xFFFF


_ENC_KEYS: set[int] | None = None


def encounter_keys() -> set[int]:
    """The u32 id of every gamecmn/encount_table row (row +0x5C, the key the game's binary search uses)."""
    global _ENC_KEYS
    if _ENC_KEYS is None:
        try:
            raw = (DATA_DIR / "packs" / "gamecmn" / "encount_table.bxon").read_bytes()
            _ENC_KEYS = {u32(raw, 0x2C + i * 96 + 0x5C) for i in range(u32(raw, 0x20))}
        except OSError:
            _ENC_KEYS = set()
    return _ENC_KEYS


# Encounter records of a layer container (docs/reference/ENCOUNTERS.md). Each starts with three (count, self-relative pointer)
# lists of 12-byte entries {u32 encounter A, u32 encounter B, u32 condition word}; list 0/1/2 hold ids that start
# x0/x1/x2 (read as the three story phases). kind, container field, record size, centre, size (or None), key word.
_ENC_KINDS = {
    88: ("monster_zone", re.compile(r"/\+0x04/items(\[\d+\])?/\+0x00/items"), 0x18, 0x24, 0x54),
    136: ("monster_spawn", re.compile(r"/\+0x04/items(\[\d+\])?/\+0x08/items"), 0x30, None, 0x84),
    60: ("encounter_area", re.compile(r"/\+0x04/items(\[\d+\])?/\+0x18/items"), 0x18, 0x24, 0x38),
}


def _encounter_object(path: str, size, off: int, raw: bytes) -> dict | None:
    spec = _ENC_KINDS.get(size)
    if spec is None or not spec[1].search(path) or off + size > len(raw):
        return None
    kind, _, at_pos, at_size, at_key = spec
    keys = encounter_keys()
    props = []
    for phase, so in enumerate((0x00, 0x08, 0x10), 1):
        count, ptr = u32(raw, off + so), u32(raw, off + so + 4)
        if count == 0:
            continue
        # self-relative and 32-bit: a record moved by an append (level_records) points back at its old lists
        base = (off + so + 4 + ptr) & 0xFFFFFFFF
        if count > 40 or base + 12 * count > len(raw):
            return None
        for j in range(count):
            e = base + 12 * j
            a, b = u32(raw, e), u32(raw, e + 4)
            if any(v != 0xFFFFFFFF and v not in keys for v in (a, b)):
                return None
            tag = f"story {phase}" + (f" #{j + 1}" if count > 1 else "")
            hint = (f"encounter id (row +0x5C of gamecmn/encount_table) of list +0x{so:02X} entry {j}; "
                    "4294967295 = none. List 1/2/3 hold ids starting x0/x1/x2: read as story phase (unproven)")
            props.append({"name": f"{tag} · A", "offset": f"0x{e:X}", "type": "u32", "value": a, "editable": True,
                          "hint": hint + ". Set A is the default"})
            props.append({"name": f"{tag} · B", "offset": f"0x{e + 4:X}", "type": "u32", "value": b, "editable": True,
                          "hint": hint + ". The game takes B instead of A when a spawn flag is 1 (code 0x62AA7C; maybe night, unproven)"})
            props.append({"name": f"{tag} · when", "offset": f"0x{e + 8:X}", "type": "u8", "value": raw[e + 8], "editable": True,
                          "hint": "condition bits: the entry is used when they share a bit with the spawn context (code 0x62FA90); 7 on most, 1 and 2 on paired entries"})
    if not props:
        return None
    pos = [f32(raw, off + at_pos + i * 4) for i in range(3)]
    if not all(plausible(v) for v in pos):
        return None
    scale = [1.0, 1.0, 1.0]
    offsets = {"position": [f"0x{off + at_pos + i * 4:X}" for i in range(3)]}
    if at_size is not None:
        scale = [f32(raw, off + at_size + i * 4) for i in range(3)]
        if all(plausible(v) and v > 0 for v in scale):
            offsets["scale"] = [f"0x{off + at_size + i * 4:X}" for i in range(3)]
        else:
            scale = [1.0, 1.0, 1.0]
    # the three story-phase list heads (count, self-relative pointer from head+4): pointing an empty list at a filled one's
    # entries makes those monsters appear in that act too, with no new bytes (docs/reference/ENCOUNTERS.md, emulator-proven)
    for phase, so in enumerate((0x00, 0x08, 0x10), 1):
        props.append({"name": f"phase {phase} list count", "offset": f"0x{off + so:X}", "type": "u32",
                      "value": u32(raw, off + so), "editable": True, "hint": f"number of entries of story phase {phase}"})
        props.append({"name": f"phase {phase} list pointer", "offset": f"0x{off + so + 4:X}", "type": "u32",
                      "value": u32(raw, off + so + 4), "editable": True,
                      "hint": f"self-relative pointer (from this word + 4) to the entries of story phase {phase}"})
    if kind == "monster_spawn":
        # floats after the position (docs/reference/ENCOUNTERS.md, "Roaming symbols": code-traced, not all emulator-tested)
        for rel, name, hint in (
                (0x48, "spread", "wander radius: symbols appear (without a fixed spawn point) and wander this far from the point; "
                                 "retail 2..10. Wander targets ignore walls, so keep it inside the walkable area"),
                (0x4C, "activation distance", "20 in retail; read as the distance at which the point spawns symbols (unproven)"),
                (0x54, "extra leash", "added to the wander radius for how far a symbol may chase before turning back"),
                (0x5C, "float +0x5C", "unknown float"),
                (0x60, "spread 3", "third radius (retail like +0x48; unproven)"),
                (0x64, "float +0x64", "unknown float"),
                (0x68, "float +0x68", "always 10 in retail")):
            bits = u32(raw, off + rel)
            if plausible(struct.unpack("<f", struct.pack("<I", bits))[0]):
                props.append({"name": name, "offset": f"0x{off + rel:X}", "type": "f32", "value": bits, "editable": True,
                              "hint": hint + ". Stored as a float; Save to mod writes it as one"})
        # walk path (+0x18 list) and fixed spawn position (+0x20 list): each a (count, self-relative pointer) to one header
        # {u32 point count, i32 pointer from header+4 to 12-byte points, u8 mode (0 = follow), u8 end}. Exported as f32
        # props "walk N x/y/z" and "spawn at x/y/z"; the editor draws them and moves them with the point ("anchor" = the
        # position at export, never written)
        for field, label in ((0x18, "walk"), (0x20, "spawn at")):
            n, rel = u32(raw, off + field), u32(raw, off + field + 4)
            if n == 0:
                continue
            head = (off + field + 4 + rel) & 0xFFFFFFFF
            if head + 12 > len(raw):
                continue
            count, prel = u32(raw, head), u32(raw, head + 4)
            pts = (head + 4 + prel) & 0xFFFFFFFF
            if not 0 < count <= 32 or pts + 12 * count > len(raw):
                continue
            if label == "spawn at":
                count = 1
            for j in range(count):
                for a, axis in enumerate("xyz"):
                    at = pts + 12 * j + 4 * a
                    name = f"walk {j + 1} {axis}" if label == "walk" else f"spawn at {axis}"
                    what = (f"walk path point {j + 1} of {count}: symbols of this point patrol through the points in order "
                            "(and ignore the leash)") if label == "walk" else "fixed spawn position: symbols appear here instead of scattering"
                    props.append({"name": name, "offset": f"0x{at:X}", "type": "f32", "value": u32(raw, at), "editable": True,
                                  "hint": what + ". Drawn in the viewport; moves with the spawn point"})
            if label == "walk":
                props.append({"name": "walk mode", "offset": f"0x{head + 8:X}", "type": "u8", "value": raw[head + 8],
                              "editable": True, "hint": "0 = symbols follow the path (code 0x179430); other values: not traced"})
        if any(p["name"].startswith(("walk ", "spawn at ")) for p in props):
            for a, axis in enumerate("xyz"):
                props.append({"name": f"anchor {axis}", "offset": "", "type": "f32", "value": u32(raw, off + at_pos + 4 * a),
                              "editable": False, "hint": "position at export; the editor moves the path by position - anchor"})
    props.append({"name": "key", "offset": f"0x{off + at_key:X}", "type": "u32", "value": u32(raw, off + at_key),
                  "editable": False, "hint": "top byte = level group id (like an actor's key 60); low bytes look like a record id"})
    return {
        "kind": kind,
        "shape": size,
        "path": path,
        "record_offset": f"0x{off:X}",
        "position": pos,
        "scale": scale,
        "rotation": [0.0, 0.0, 0.0],
        "field_offsets": offsets,
        "props": props,
    }


def collect_records(node, path="root"):
    """Yield (path, record) for every structural record with an offset and size."""
    if isinstance(node, dict):
        if "$offset" in node and "$size" in node:
            yield path, node
        for k, v in node.items():
            if k.startswith("$"):
                continue
            yield from collect_records(v, f"{path}/{k}")
    elif isinstance(node, list):
        for i, v in enumerate(node):
            yield from collect_records(v, f"{path}[{i}]")


PARTY_NAMES = {1: "Erik", 2: "Veronica", 3: "Serena", 4: "Sylvando", 5: "Jade", 6: "Rab", 7: "Hendrik",
               27: "Serena (story variant)"}


def candidate_objects(struct: dict, raw: bytes) -> list[dict]:
    """Extract transform-like records from the structural graph.

    The two recurring shapes are:
      * 68 bytes: position xyz, duplicate xyz, zero block, size xyz, type marker
      * 120 bytes: position xyz, ..., scale xyz, ..., rotation xyz/radians, flags
    Both are exposed with their exact byte offsets so edits are reversible.
    """
    # Map exit event hashes (u32 at +0x14 of +0x68 exit records) -> 3D world position from the
    # owning +0x188 trigger volume (+0x00 68-byte box position, +0x18 u32 hash list).
    def rot_at(at: int) -> list[float]:
        """Euler rotation (radians) stored as three floats; zeros when the words are not angles."""
        r = [f32(raw, at + i * 4) for i in range(3)] if at + 12 <= len(raw) else [0.0] * 3
        return r if all(math.isfinite(v) and abs(v) <= 7.0 for v in r) else [0.0, 0.0, 0.0]

    exit_positions: dict[int, list[float]] = {}
    exit_boxes: dict[int, tuple[int, int]] = {}         # event hash -> (box record offset, volume record offset)
    for path, rec in collect_records(struct.get("root")):
        if "/+0x188/items" in path and path.endswith("]") or path.endswith("/+0x188/items"):
            box = rec.get("+0x00", {}).get("items")
            if isinstance(box, list):
                box = box[0] if box else None
            if not isinstance(box, dict) or "$offset" not in box:
                continue
            boff = int(box["$offset"], 16)
            if boff + 12 > len(raw):
                continue
            bpos = [f32(raw, boff + i * 4) for i in range(3)]
            if not all(plausible(v) for v in bpos):
                continue
            evs = rec.get("+0x18", {}).get("items")
            if evs is None:
                continue
            if not isinstance(evs, list):
                evs = [evs]
            for ev in evs:
                if isinstance(ev, dict) and "$offset" in ev:
                    eoff = int(ev["$offset"], 16)
                    if eoff + 4 <= len(raw):
                        exit_positions.setdefault(u32(raw, eoff), bpos)
                        exit_boxes.setdefault(u32(raw, eoff), (boff, int(rec["$offset"], 16)))

    out = []
    for path, rec in collect_records(struct.get("root")):
        size = rec.get("$size")
        off = int(rec["$offset"], 16)
        enc = _encounter_object(path, size, off, raw)
        if enc is not None:
            out.append(enc)
            continue
        if size == 100 and "/+0x1F0/items" in path:
            # field actor (NPC or monster): confirmed in the emulator, docs/reference/LEVEL_FORMAT.md
            px, py, pz = (f32(raw, off + 0x20 + i * 4) for i in range(3))
            rx, ry, rz = (f32(raw, off + 0x2C + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                if not all(plausible(v) for v in (rx, ry, rz)):
                    rx = ry = rz = 0.0
                entity = u32(raw, off + 0x5C)
                out.append({
                    "kind": "actor",
                    "shape": 100,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": [rx, ry, rz],
                    "field_offsets": {
                        "position": [f"0x{off + 0x20:X}", f"0x{off + 0x24:X}", f"0x{off + 0x28:X}"],
                        "rotation": [f"0x{off + 0x2C:X}", f"0x{off + 0x30:X}", f"0x{off + 0x34:X}"],
                    },
                    "props": [
                        {"name": "entity id", "offset": f"0x{off + 0x5C:X}", "type": "u16", "value": entity & 0xFFFF,
                         "editable": True, "hint": "which character or monster this is; scripts call GetActorID(id)"},
                        {"name": "entity class", "offset": f"0x{off + 0x5E:X}", "type": "u16", "value": entity >> 16,
                         "editable": True, "hint": "0x300 usual, 0x100 / 0x200 variants (unknown meaning)"},
                        {"name": "flags 54", "offset": f"0x{off + 0x54:X}", "type": "u32", "value": u32(raw, off + 0x54),
                         "editable": False, "hint": "unknown"},
                        {"name": "pose", "offset": f"0x{off + 0x59:X}", "type": "u8", "value": raw[off + 0x59],
                         "editable": True, "hint": "idle pose: 0 = standing (4,442 records), 1 = sitting cross-legged (emulator: a "
                                                   "character added from the seated donor sat down until this was 0). Other values "
                                                   "(2, 3, 10, 23 ... on 1,500 records) are other poses, not checked one by one"},
                        {"name": "flags 58", "offset": f"0x{off + 0x58:X}", "type": "u32", "value": u32(raw, off + 0x58),
                         "editable": False, "hint": "the whole word; its second byte is the pose above, 0xFF0000 on most characters"},
                        {"name": "key 60", "offset": f"0x{off + 0x60:X}", "type": "u32", "value": u32(raw, off + 0x60),
                         "editable": False, "hint": "unknown"},
                    ],
                })
            continue
        if size == 116 and "/+0x1F8/items" in path:
            # party layout slot (camps, party scenes; 2D twin = level2d +0xE0, tools/map2d.py): position +0x28,
            # rotation +0x34, u16 slot +0x68, u16 player id +0x6A (1 Erik ... 7 Hendrik), key +0x70 (top byte = level
            # work). The camp script enables ONE layout at random (works 10..15), so the editor shows the first one.
            px, py, pz = (f32(raw, off + 0x28 + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                player = int.from_bytes(raw[off + 0x6A:off + 0x6C], "little")
                work = raw[off + 0x73]
                out.append({
                    "kind": "actor",
                    "shape": 116,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": rot_at(off + 0x34),
                    "label": PARTY_NAMES.get(player, f"Party member {player}"),
                    "party_member": player,
                    "work": work,
                    "field_offsets": {"position": [f"0x{off + 0x28 + i * 4:X}" for i in range(3)],
                                      "rotation": [f"0x{off + 0x34 + i * 4:X}" for i in range(3)]},
                    "props": [
                        {"name": "party slot", "offset": f"0x{off + 0x68:X}", "type": "u16",
                         "value": int.from_bytes(raw[off + 0x68:off + 0x6A], "little"), "editable": False, "hint": "1..8"},
                        {"name": "player id", "offset": f"0x{off + 0x6A:X}", "type": "u16", "value": player, "editable": True,
                         "hint": "which party member sits here: 1 Erik, 2 Veronica, 3 Serena, 4 Sylvando, 5 Jade, 6 Rab, 7 Hendrik, 27 Serena (story variant)"},
                        {"name": "level work", "offset": f"0x{off + 0x73:X}", "type": "u8", "value": work, "editable": False,
                         "hint": "the layout's level work id; the camp script picks one of 10/11/12 (13/14/15 after flag 418) at random"},
                    ],
                })
            continue
        if size == 104 and "/+0x200/items" in path:
            # the two props of a party layout: horse, then forge (2D +0xF0 lists kind 4 then 2 in all 240 layouts;
            # the 3D record has no kind byte of its own, so the order is what names them). Position +0x20, rotation +0x2C.
            px, py, pz = (f32(raw, off + 0x20 + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                second = path.endswith("[1]")
                out.append({
                    "kind": "gimmick",
                    "shape": 104,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": rot_at(off + 0x2C),
                    "label": "Forge" if second else "Horse",
                    "camp_prop": 2 if second else 4,
                    "work": raw[off + 0x67],
                    "field_offsets": {"position": [f"0x{off + 0x20 + i * 4:X}" for i in range(3)],
                                      "rotation": [f"0x{off + 0x2C + i * 4:X}" for i in range(3)]},
                    "props": [{"name": "level work", "offset": f"0x{off + 0x67:X}", "type": "u8", "value": raw[off + 0x67],
                               "editable": False, "hint": "the party layout this belongs to"}],
                })
            continue
        if size == 108 and "/+0x240/items" in path:
            # breakable barrel (0x2CF = 719, g3005a..b) or pot (0x2D0 = 720, g3006a..g):
            # +0x62 is the model variant (0..1 barrel, 0..6 pot), +0x64 u16 is fixed_drop_param row (65535 = empty).
            px, py, pz = (f32(raw, off + 0x48 + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                obj_type = int.from_bytes(raw[off + 0x60:off + 0x62], "little")
                variant = raw[off + 0x62]
                out.append({
                    "kind": "gimmick",
                    "label": "Barrel" if obj_type == 719 else "Pot",
                    "shape": 108,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    # rotation in radians right after the position (+0x54..+0x5C; e.g. b014_104a pots at Y = pi/2)
                    "rotation": rot_at(off + 0x54),
                    "field_offsets": {"position": [f"0x{off + 0x48:X}", f"0x{off + 0x4C:X}", f"0x{off + 0x50:X}"],
                                      "rotation": [f"0x{off + 0x54:X}", f"0x{off + 0x58:X}", f"0x{off + 0x5C:X}"]},
                    "props": [
                        {"name": "drop row", "offset": f"0x{off + 0x64:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x64:off + 0x66], "little"),
                         "editable": True, "hint": "row of fieldcmn/fixed_drop_param (item + count inside); 65535 = empty"},
                        {"name": "gimmick id", "offset": f"0x{off + 0x66:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x66:off + 0x68], "little"),
                         "editable": False, "hint": "per-level counter"},
                        {"name": "model variant", "offset": f"0x{off + 0x62:X}", "type": "u8", "value": variant,
                         "editable": True, "hint": "0..1 = barrel style (g3005a..b), 0..6 = pot style (g3006a..g)"},
                        {"name": "object type", "offset": f"0x{off + 0x60:X}", "type": "u16", "value": obj_type,
                         "editable": False, "hint": "719 (0x2CF) = barrel (g3005), 720 (0x2D0) = pot (g3006)"},
                    ],
                })
            continue
        if size == 108 and "/+0x280/items" in path:
            # signboard (0x2DF = 735, g3021a..b): +0x62 = model variant (0..1), +0x63 = book_ie text id (255 = default empty)
            px, py, pz = (f32(raw, off + 0x48 + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                obj_type = int.from_bytes(raw[off + 0x60:off + 0x62], "little")
                variant = raw[off + 0x62]
                sign_id = raw[off + 0x63]
                out.append({
                    "kind": "gimmick",
                    "label": "Sign",
                    "shape": 108,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": rot_at(off + 0x54),
                    "field_offsets": {"position": [f"0x{off + 0x48:X}", f"0x{off + 0x4C:X}", f"0x{off + 0x50:X}"],
                                      "rotation": [f"0x{off + 0x54:X}", f"0x{off + 0x58:X}", f"0x{off + 0x5C:X}"]},
                    "props": [
                        {"name": "sign id", "offset": f"0x{off + 0x63:X}", "type": "u8", "value": sign_id,
                         "editable": True, "hint": "row of the region's book_ie text bank shown when reading this sign (255 = default empty message)"},
                        {"name": "model variant", "offset": f"0x{off + 0x62:X}", "type": "u8", "value": variant,
                         "editable": True, "hint": "0 = wooden post sign (g3021a), 1 = standing sign (g3021b)"},
                        {"name": "object type", "offset": f"0x{off + 0x60:X}", "type": "u16", "value": obj_type,
                         "editable": False, "hint": "735 (0x2DF) = signboard (g3021)"},
                    ],
                })
            continue
        if size == 100 and "/+0x230/items" in path:
            # treasure chest: the drop row at +0x2E is the one the level's 2D chest record carries (level2d +0x110;
            # b011_001a 38 / 39 / 683 and d007_001a 11 / 15 / 253 / 254 in both files), position at +0x34
            px, py, pz = (f32(raw, off + 0x34 + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                out.append({
                    "kind": "gimmick",
                    "label": "Treasure chest",
                    "shape": 100,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    # rotation in radians right after the position (+0x40..+0x48): 398 of 536 chests face
                    # somewhere other than 0 (b011_001a: -pi/2, pi; b005_107a: 3pi/2)
                    "rotation": rot_at(off + 0x40),
                    "field_offsets": {"position": [f"0x{off + 0x34:X}", f"0x{off + 0x38:X}", f"0x{off + 0x3C:X}"],
                                      "rotation": [f"0x{off + 0x40:X}", f"0x{off + 0x44:X}", f"0x{off + 0x48:X}"]},
                    "props": [
                        {"name": "drop row", "offset": f"0x{off + 0x2E:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x2E:off + 0x30], "little"),
                         "editable": True, "hint": "row of fieldcmn/fixed_drop_param (item + count in the chest); same row as the 2D chest"},
                        {"name": "word 2C", "offset": f"0x{off + 0x2C:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x2C:off + 0x2E], "little"),
                         "editable": False, "hint": "unknown (0x40FF on most chests)"},
                        {"name": "object type", "offset": f"0x{off + 0x30:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x30:off + 0x32], "little"),
                         "editable": False, "hint": "0x2CB = treasure chest"},
                    ],
                })
            continue
        if size == 88 and "/+0x2E0/items" in path:
            # Tockle spot (stray spirit generator). Emulator 2026-11-16: copied into the Heliodor church it is drawn as a coloured Tockle, not as a sparkle; the classes are GmSpiritGenerator* / StraySpirit*, and the ids 0..462 fit fieldcmn/spirit_generator_table (464 rows). It was first taken for a sparkly spot. Real 3D sparkly spots (GmBeeGlitterPoint3DActor / RCommand GlitterPoint) are NOT decoded yet.
            # id at +0x50, equal to the id of the
            # level's 2D record (level2d +0x280; d007_001a 400..408 in both), position at +0x08
            px, py, pz = (f32(raw, off + 0x08 + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                out.append({
                    "kind": "gimmick",
                    "label": "Tockle spot",
                    "shape": 88,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": [0.0, 0.0, 0.0],
                    # the spot's position is stored twice: in the record and in its point list (count at +0x00,
                    # pointer at +0x04 -> 16-byte points; one point equal to the record position in all 421 spots).
                    # The game shows the spot at the POINT (emulator 2026-11-16), so both are written.
                    "field_offsets": {"position": [f"0x{off + 0x08:X}", f"0x{off + 0x0C:X}", f"0x{off + 0x10:X}"],
                                      **({"position_shadow": [f"0x{off + 4 + u32(raw, off + 4) + i * 4:X}" for i in range(3)]}
                                         if u32(raw, off) >= 1 and off + 4 + u32(raw, off + 4) + 12 <= len(raw) else {})},
                    "props": [
                        {"name": "spirit row", "offset": f"0x{off + 0x50:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x50:off + 0x52], "little"),
                         "editable": True, "hint": "row of fieldcmn/spirit_generator_table (which Tockle appears here); not decoded further"},
                        {"name": "word 44", "offset": f"0x{off + 0x44:X}", "type": "u32", "value": u32(raw, off + 0x44),
                         "editable": False, "hint": "120 / 180 / 240 in d007_001a's three story groups (unknown)"},
                    ],
                })
            continue
        if size == 104 and "/+0x218/items" in path:
            # roaming symbol (candidate monster, dungeon levels, docs/reference/CUSTOM_ROOM.md): position at +0x20, the word at +0x5C = (u16 type, u16 group)
            px, py, pz = (f32(raw, off + 0x20 + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                out.append({
                    "kind": "symbol",
                    "shape": 104,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": [0.0, 0.0, 0.0],
                    "field_offsets": {"position": [f"0x{off + 0x20:X}", f"0x{off + 0x24:X}", f"0x{off + 0x28:X}"]},
                    "props": [
                        {"name": "type", "offset": f"0x{off + 0x5C:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x5C:off + 0x5E], "little"),
                         "editable": False, "hint": "2 on every record seen"},
                        {"name": "group", "offset": f"0x{off + 0x5E:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x5E:off + 0x60], "little"),
                         "editable": True, "hint": "unknown id (0x8F..0xDC in d001_001a). NOT an encounter: monsters come from the Monster zone / spawn point records (docs/reference/ENCOUNTERS.md)"},
                        {"name": "flags 54", "offset": f"0x{off + 0x54:X}", "type": "u32", "value": u32(raw, off + 0x54),
                         "editable": False, "hint": "0x1010000 / 0x1010001"},
                        {"name": "key 64", "offset": f"0x{off + 0x64:X}", "type": "u32", "value": u32(raw, off + 0x64),
                         "editable": False, "hint": "0x0A...... like the actor key"},
                    ],
                })
            continue
        if (size == 120 and "/+0x248/items" in path) or (size == 124 and ("/+0x250/items" in path or "/+0x260/items" in path)):
            # 3D door (+0x248, 120B, g3002), double door (+0x250, 124B, g3003), gate (+0x260, 124B, g3004):
            # world position at +0x50..+0x58, rotation at +0x5C..+0x64, object type u16 at +0x68, variant u8 at +0x6A
            px, py, pz = (f32(raw, off + 0x50 + i * 4) for i in range(3))
            rx, ry, rz = (f32(raw, off + 0x5C + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                if not all(plausible(v) for v in (rx, ry, rz)):
                    rx = ry = rz = 0.0
                obj_type = int.from_bytes(raw[off + 0x68:off + 0x6A], "little")
                variant = raw[off + 0x6A]
                door_label = {716: "Door", 717: "Double door", 718: "Gate"}.get(obj_type, "Door")
                out.append({
                    "kind": "gimmick",
                    "label": door_label,
                    "shape": size,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": [rx, ry, rz],
                    "field_offsets": {
                        "position": [f"0x{off + 0x50:X}", f"0x{off + 0x54:X}", f"0x{off + 0x58:X}"],
                        "rotation": [f"0x{off + 0x5C:X}", f"0x{off + 0x60:X}", f"0x{off + 0x64:X}"],
                    },
                    "props": [
                        {"name": "object type", "offset": f"0x{off + 0x68:X}", "type": "u16", "value": obj_type,
                         "editable": False, "hint": "716 = Door (g3002), 717 = Double door (g3003), 718 = Gate (g3004)"},
                        {"name": "variant", "offset": f"0x{off + 0x6A:X}", "type": "u8", "value": variant,
                         "editable": True, "hint": "door style / model variant"},
                    ],
                })
            continue
        if size == 72 and "/+0x268/items" in path:
            # dresser / wardrobe: position at +0x24, rotation at +0x30, u16 drop row of fixed_drop_param at +0x40
            px, py, pz = (f32(raw, off + 0x24 + i * 4) for i in range(3))
            rx, ry, rz = (f32(raw, off + 0x30 + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                if not all(plausible(v) for v in (rx, ry, rz)):
                    rx = ry = rz = 0.0
                out.append({
                    "kind": "gimmick",
                    "label": "Dresser / Wardrobe",
                    "shape": 72,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": [rx, ry, rz],
                    "field_offsets": {
                        "position": [f"0x{off + 0x24:X}", f"0x{off + 0x28:X}", f"0x{off + 0x2C:X}"],
                        "rotation": [f"0x{off + 0x30:X}", f"0x{off + 0x34:X}", f"0x{off + 0x38:X}"],
                    },
                    "props": [
                        {"name": "drop row", "offset": f"0x{off + 0x40:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x40:off + 0x42], "little"),
                         "editable": True, "hint": "row of fieldcmn/fixed_drop_param (item / gold / coins in this dresser or wardrobe); 65535 = empty"},
                        {"name": "gimmick id", "offset": f"0x{off + 0x42:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x42:off + 0x44], "little"),
                         "editable": False, "hint": "1023 = none"},
                        {"name": "model variant", "offset": f"0x{off + 0x3E:X}", "type": "u8", "value": raw[off + 0x3E],
                         "editable": True, "hint": "0..17 = dresser / wardrobe style (g3007a..r)"},
                        {"name": "object type", "offset": f"0x{off + 0x3C:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x3C:off + 0x3E], "little"),
                         "editable": False, "hint": "0x2D1 = dresser / wardrobe"},
                    ],
                })
            continue
        if size == 72 and "/+0x270/items" in path:
            # drawer: position at +0x24, rotation at +0x30, u16 drop row of fixed_drop_param at +0x40
            px, py, pz = (f32(raw, off + 0x24 + i * 4) for i in range(3))
            rx, ry, rz = (f32(raw, off + 0x30 + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                if not all(plausible(v) for v in (rx, ry, rz)):
                    rx = ry = rz = 0.0
                out.append({
                    "kind": "gimmick",
                    "label": "Drawer",
                    "shape": 72,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": [rx, ry, rz],
                    "field_offsets": {
                        "position": [f"0x{off + 0x24:X}", f"0x{off + 0x28:X}", f"0x{off + 0x2C:X}"],
                        "rotation": [f"0x{off + 0x30:X}", f"0x{off + 0x34:X}", f"0x{off + 0x38:X}"],
                    },
                    "props": [
                        {"name": "drop row", "offset": f"0x{off + 0x40:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x40:off + 0x42], "little"),
                         "editable": True, "hint": "row of fieldcmn/fixed_drop_param (item / gold / coins in this drawer); 65535 = empty"},
                        {"name": "gimmick id", "offset": f"0x{off + 0x42:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x42:off + 0x44], "little"),
                         "editable": False, "hint": "1023 = none"},
                        {"name": "model variant", "offset": f"0x{off + 0x3E:X}", "type": "u8", "value": raw[off + 0x3E],
                         "editable": True, "hint": "0..16 = drawer style (g3008a..q)"},
                        {"name": "object type", "offset": f"0x{off + 0x3C:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x3C:off + 0x3E], "little"),
                         "editable": False, "hint": "0x2D2 = drawer"},
                    ],
                })
            continue
        if size == 72 and "/+0x2A0/items" in path:
            # bookshelf: position at +0x24, rotation at +0x30, direct u16 item id (recipe book) at +0x3C (65535 = none)
            px, py, pz = (f32(raw, off + 0x24 + i * 4) for i in range(3))
            rx, ry, rz = (f32(raw, off + 0x30 + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                if not all(plausible(v) for v in (rx, ry, rz)):
                    rx = ry = rz = 0.0
                out.append({
                    "kind": "gimmick",
                    "label": "Bookshelf",
                    "shape": 72,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": [rx, ry, rz],
                    "field_offsets": {
                        "position": [f"0x{off + 0x24:X}", f"0x{off + 0x28:X}", f"0x{off + 0x2C:X}"],
                        "rotation": [f"0x{off + 0x30:X}", f"0x{off + 0x34:X}", f"0x{off + 0x38:X}"],
                    },
                    "props": [
                        {"name": "book item", "offset": f"0x{off + 0x3C:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x3C:off + 0x3E], "little"),
                         "editable": True, "hint": "item id (recipe book / item found on this bookshelf); 65535 = none"},
                    ],
                })
            continue
        if size == 24 and "/+0x298/items" in path:
            # sparkly spot (GmGlitterPoint3DActor): position, radius (1.0 in all), u16 row of fieldcmn/glitter_drop_param
            # at +0x10 (the item it gives), u16 gimmick id at +0x12 (1023 = none), key at +0x14. 377 in the game.
            px, py, pz = (f32(raw, off + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz)):
                row = int.from_bytes(raw[off + 0x10:off + 0x12], "little")
                out.append({
                    "kind": "gimmick",
                    "label": "Sparkly spot",
                    "shape": 24,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": [0.0, 0.0, 0.0],
                    "field_offsets": {"position": [f"0x{off:X}", f"0x{off + 4:X}", f"0x{off + 8:X}"]},
                    "props": [
                        {"name": "glitter row", "offset": f"0x{off + 0x10:X}", "type": "u16", "value": row,
                         "editable": True, "hint": "row of fieldcmn/glitter_drop_param: the item the spot gives (65535 in the table = random materials of the area)"},
                        {"name": "glitter item", "offset": "", "type": "u16", "value": _glitter_item(row),
                         "editable": False, "hint": "item of that row in the game's table (65535 = random materials)"},
                        {"name": "gimmick id", "offset": f"0x{off + 0x12:X}", "type": "u16", "value": int.from_bytes(raw[off + 0x12:off + 0x14], "little"),
                         "editable": False, "hint": "1023 = none"},
                    ],
                })
            continue
        if size == 24 and "/+0x68/items" in path:
            # map-jump table entry: low half of the word at +0x0C = destination map id (row of syscmn/level_map),
            # high half = locator / kind (docs/reference/LEVEL_FORMAT.md, Warps). Its 3D position comes from the matching
            # +0x188 trigger volume whose +0x18 event hash matches word 14 (+0x14).
            if u32(raw, off + 0x08) == 0xFFFFFFFF:
                word = u32(raw, off + 0x0C)
                h = u32(raw, off + 0x14)
                out.append({
                    "kind": "exit",
                    "shape": 24,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": exit_positions.get(h, [0.0, 0.0, 0.0]),
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": [0.0, 0.0, 0.0],
                    # moving an exit moves its +0x188 trigger volume box (position + its shadow copy, like a placement)
                    "field_offsets": ({"position": [f"0x{exit_boxes[h][0] + i * 4:X}" for i in range(3)],
                                       "position_shadow": [f"0x{exit_boxes[h][0] + 0x0C + i * 4:X}" for i in range(3)]}
                                      if h in exit_boxes else {}),
                    # the trigger volume record: an imported exit brings it along (same event hash)
                    "companion": f"0x{exit_boxes[h][1]:X}" if h in exit_boxes else None,
                    "props": [
                        {"name": "destination map", "offset": f"0x{off + 0x0C:X}", "type": "u16", "value": word & 0xFFFF,
                         "editable": True, "hint": "row of syscmn/level_map: the level this exit leads to"},
                        {"name": "locator", "offset": f"0x{off + 0x0E:X}", "type": "u16", "value": word >> 16,
                         "editable": True, "hint": "where the player arrives / exit kind (high half of the word)"},
                        {"name": "word 10", "offset": f"0x{off + 0x10:X}", "type": "u32", "value": u32(raw, off + 0x10),
                         "editable": False, "hint": "unknown (0x30001FF on most exits)"},
                        {"name": "word 14", "offset": f"0x{off + 0x14:X}", "type": "u32", "value": u32(raw, off + 0x14),
                         "editable": False, "hint": "unknown (looks like a hash / id)"},
                    ],
                })
            continue
        if size == 48 and "/+0x1B8/items" in path:
            # door / exit trigger volume (candidate, docs/reference/LEVEL_FORMAT.md, Warps): map id in the low half of +0x28
            tag = int.from_bytes(raw[off + 0x2A:off + 0x2C], "little")  # (`struct` is a parameter here)
            dest = int.from_bytes(raw[off + 0x28:off + 0x2A], "little")
            px, py, pz = (f32(raw, off + 0x10 + i * 4) for i in range(3))
            if tag == 0x4003 and 0x100 <= dest < 0x1000 and all(plausible(v) for v in (px, py, pz)):
                ry = f32(raw, off + 0x20)
                out.append({
                    "kind": "trigger",
                    "shape": 48,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [1.0, 1.0, 1.0],
                    "rotation": [0.0, ry if plausible(ry) else 0.0, 0.0],
                    "field_offsets": {
                        "position": [f"0x{off + 0x10:X}", f"0x{off + 0x14:X}", f"0x{off + 0x18:X}"],
                        "rotation": [f"0x{off + 0x1C:X}", f"0x{off + 0x20:X}", f"0x{off + 0x24:X}"],
                    },
                    "props": [
                        {"name": "trigger id", "offset": f"0x{off + 0x28:X}", "type": "u16", "value": dest,
                         "editable": True,
                         "hint": "level-local trigger id (not a map id); see docs/reference/LEVEL_FORMAT.md, Warps"},
                        {"name": "tag", "offset": f"0x{off + 0x2A:X}", "type": "u16", "value": tag,
                         "editable": False, "hint": "0x4003 on every trigger seen"},
                        {"name": "word 08", "offset": f"0x{off + 0x08:X}", "type": "u32", "value": u32(raw, off + 0x08),
                         "editable": False, "hint": "unknown"},
                        {"name": "word 0C", "offset": f"0x{off + 0x0C:X}", "type": "u32", "value": u32(raw, off + 0x0C),
                         "editable": False, "hint": "unknown"},
                        {"name": "word 2C", "offset": f"0x{off + 0x2C:X}", "type": "u32", "value": u32(raw, off + 0x2C),
                         "editable": False, "hint": "unknown (looks like a hash)"},
                    ],
                })
            continue
        if size == 68:
            px, py, pz = (f32(raw, off + i * 4) for i in range(3))
            sx, sy, sz = (f32(raw, off + 0x30 + i * 4) for i in range(3))
            kind = u32(raw, off + 0x3C)
            if all(plausible(v) for v in (px, py, pz, sx, sy, sz)):
                out.append({
                    "kind": "placement",
                    "shape": 68,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [sx, sy, sz],
                    "rotation": [0.0, 0.0, 0.0],
                    "type": f"0x{kind:08X}",
                    "field_offsets": {
                        "position": [f"0x{off + 0x00:X}", f"0x{off + 0x04:X}", f"0x{off + 0x08:X}"],
                        "position_shadow": [f"0x{off + 0x0C:X}", f"0x{off + 0x10:X}", f"0x{off + 0x14:X}"],
                        "scale": [f"0x{off + 0x30:X}", f"0x{off + 0x34:X}", f"0x{off + 0x38:X}"],
                    },
                })
        elif size == 120:
            px, py, pz = (f32(raw, off + i * 4) for i in range(3))
            sx, sy, sz = (f32(raw, off + 0x18 + i * 4) for i in range(3))
            rx, ry, rz = (f32(raw, off + 0x60 + i * 4) for i in range(3))
            if all(plausible(v) for v in (px, py, pz, sx, sy, sz)):
                if not all(plausible(v) for v in (rx, ry, rz)):
                    rx = ry = rz = 0.0
                out.append({
                    "kind": "transform",
                    "shape": 120,
                    "path": path,
                    "record_offset": f"0x{off:X}",
                    "position": [px, py, pz],
                    "scale": [sx, sy, sz],
                    "rotation": [rx, ry, rz],
                    "field_offsets": {
                        "position": [f"0x{off + 0x00:X}", f"0x{off + 0x04:X}", f"0x{off + 0x08:X}"],
                        "scale": [f"0x{off + 0x18:X}", f"0x{off + 0x1C:X}", f"0x{off + 0x20:X}"],
                        "rotation": [f"0x{off + 0x60:X}", f"0x{off + 0x64:X}", f"0x{off + 0x68:X}"],
                    },
                })
    # Stable ordering by source offset.
    out.sort(key=lambda x: int(x["record_offset"], 16))
    # chests and sparkly spots were added later: they get ids of their own so the numbered ids of the other
    # records (which saved editor projects refer to) stay what they were
    i = 0
    for obj in out:
        if obj.get("label") in ("Treasure chest", "Tockle spot", "Sparkly spot", "Dresser / Wardrobe", "Drawer", "Bookshelf", "Sign", "Door", "Double door", "Gate")                 or "party_member" in obj or "camp_prop" in obj:
            obj["id"] = f"g_{obj['record_offset']}"
        else:
            obj["id"] = f"{i:03d}_{obj['record_offset']}"
            i += 1
    return out


def map_ids() -> list[str]:
    root = DATA_DIR / "packs" / "level3d"
    if not root.is_dir():
        return []
    return sorted(p.name for p in root.iterdir() if p.is_dir() and (p / "level3d.bxon").is_file())


def find_background(map_id: str) -> str | None:
    p = DATA_DIR / "packs" / "3d" / "bg" / map_id / f"{map_id}.bch"
    if p.is_file():
        return str(p.relative_to(PROJECT_ROOT))
    # Campaign/cutscene variants are separate; the base map is the editor target.
    matches = sorted((DATA_DIR / "packs" / "3d" / "bg").glob(f"{map_id}*/*.bch"))
    return str(matches[0].relative_to(PROJECT_ROOT)) if matches else None


def decode_map(map_id: str) -> dict:
    src = DATA_DIR / "packs" / "level3d" / map_id / "level3d.bxon"
    raw = src.read_bytes()
    struct_data = StructDecoder(raw).decode()
    scene = {
        "format": "DQXI_LEVEL3D",
        "id": map_id,
        "source": str(src.relative_to(PROJECT_ROOT)),
        "background_bch": find_background(map_id),
        "level2d_source": str((DATA_DIR / "packs" / "level2d" / map_id / "level2d.bxon").relative_to(PROJECT_ROOT))
        if (DATA_DIR / "packs" / "level2d" / map_id / "level2d.bxon").is_file() else None,
        "size": len(raw),
        "objects": candidate_objects(struct_data, raw),
        "structure": struct_data,
    }
    return scene


def export_maps(limit: int | None, only: str | None) -> int:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    ids = map_ids()
    if only:
        ids = [i for i in ids if i == only]
    if limit:
        ids = ids[:limit]
    print(f"Decoding {len(ids)} level packs into {OUT_DIR}...")
    rows = []
    started = time.time()
    for i, map_id in enumerate(ids, 1):
        try:
            scene = decode_map(map_id)
            target = OUT_DIR / map_id
            target.mkdir(parents=True, exist_ok=True)
            structure = scene.pop("structure")
            (target / "scene.json").write_text(json.dumps(scene, indent=2, ensure_ascii=False), encoding="utf-8")
            (target / "structure.json").write_text(json.dumps(structure, indent=2), encoding="utf-8")
            # Keep the exact source BXONs next to the editable scene so a map is
            # self-contained: 3D placements, 2D map, and the dense map grid.
            source_bxon = DATA_DIR / "packs" / "level3d" / map_id / "level3d.bxon"
            if source_bxon.is_file():
                (target / "level3d.source.bxon").write_bytes(source_bxon.read_bytes())
            for member in ("level2d.bxon", "leveldmap.bxon"):
                p = DATA_DIR / "packs" / "level2d" / map_id / member
                if p.is_file():
                    (target / member).write_bytes(p.read_bytes())
            rows.append({"map": map_id, "objects": len(scene["objects"]), "background": scene["background_bch"]})
        except Exception as exc:
            print(f"  [ERROR] {map_id}: {exc}")
        if i % 50 == 0 or i == len(ids):
            print(f"  {i}/{len(ids)} maps ({i / max(time.time() - started, 1e-6):.1f}/s)")
    (OUT_DIR / "maps_summary.json").write_text(json.dumps({
        "maps": len(rows),
        "objects": sum(r["objects"] for r in rows),
        "rows": rows,
    }, indent=2), encoding="utf-8")
    print(f"Exported {len(rows)} maps with {sum(r['objects'] for r in rows)} candidate objects")
    return 0


def export_donors() -> int:
    """`game_assets/maps/donors.json`: one record of every kind of object, each from the first level that has it and
    whose record sits directly in a layer container. The Level Editor's Add menu copies such a record into a level
    that has none of the kind (tools/level_records.py `import`)."""
    from tools import level_records

    def title(obj: dict) -> str | None:
        props = {p["name"]: p["value"] for p in obj.get("props", [])}
        if obj["kind"] == "gimmick":
            if obj.get("label"):
                return obj["label"]
            ot = props.get("object type")
            if ot == 719:
                return "Barrel"
            if ot == 720:
                return "Pot"
            if ot == 735:
                return "Sign"
            return None
        return {"actor": "Character (NPC)", "trigger": "Trigger", "symbol": "Symbol (unknown 104-byte record)",
                "monster_zone": "Monster zone", "monster_spawn": "Monster spawn point", "encounter_area": "Encounter area",
                "exit": "Exit"}.get(obj["kind"])

    wanted = ["Character (NPC)", "Treasure chest", "Pot", "Barrel", "Dresser / Wardrobe", "Drawer", "Bookshelf",
              "Sign", "Sparkly spot", "Tockle spot", "Door", "Double door", "Gate",
              "Trigger", "Symbol (unknown 104-byte record)",
              "Monster zone", "Monster spawn point", "Encounter area", "Exit"]
    found: dict[str, dict] = {}
    preferred = {"Monster spawn point": ("d002_003a", "0x1DC4")}       # emulator-proven in a custom dungeon level
    for map_id in [m for m, _ in preferred.values()] + map_ids():
        if len(found) == len(wanted):
            break
        scene_path = OUT_DIR / map_id / "scene.json"
        if not scene_path.is_file():
            continue
        scene = json.loads(scene_path.read_text(encoding="utf-8"))
        level = None
        for obj in scene.get("objects", []):
            name = title(obj)
            if name is None or name in found or name not in wanted:
                continue
            if name in preferred and (map_id, obj["record_offset"]) != preferred[name]:
                continue
            # a standing character: the first one found used to be a seated Erik, and every character added from it sat down
            if name == "Character (NPC)" and any(p["name"] == "pose" and p["value"] != 0 for p in obj.get("props", [])):
                continue
            # prefer empty, standard-variant Pot / Barrel donors so newly placed ones start clean
            if name in ("Pot", "Barrel"):
                props = {p["name"]: p["value"] for p in obj.get("props", [])}
                if props.get("drop row", 65535) != 65535 or props.get("model variant", props.get("interaction kind", 0)) != 0:
                    continue
            if level is None:
                level = level_records.Level((DATA_DIR / "packs" / "level3d" / map_id / "level3d.bxon").read_bytes())
            try:
                arr, _ = level.unit_for(int(obj["record_offset"], 16))
            except level_records.RecordError:
                continue
            if arr.parent is None or arr.parent.esize <= level_records.MAX_WRAPPER * 2:
                continue
            found[name] = {"title": name, "level": map_id, "object": obj}
    out = [found[n] for n in wanted if n in found]
    (OUT_DIR / "donors.json").write_text(json.dumps({"format": "DQXI_DONORS", "donors": out}, ensure_ascii=False), encoding="utf-8")
    print(f"{len(out)} kinds of object -> {OUT_DIR / 'donors.json'}: " + ", ".join(f"{d['title']} ({d['level']})" for d in out))
    return 0


def write_edit(raw: bytearray, off: int, edit: dict) -> None:
    """One edit of a project file: a float by default, or ``"type"``: u8 / u16 / u32 / f32."""
    kind = edit.get("type", "f32")
    value = edit["value"]
    if kind == "f32":
        struct.pack_into("<f", raw, off, float(value))
    elif kind in ("u8", "u16", "u32"):
        size = {"u8": 1, "u16": 2, "u32": 4}[kind]
        number = int(value)
        if not 0 <= number < (1 << (8 * size)):
            raise ValueError(f"offset 0x{off:X}: {number} does not fit {kind}")
        raw[off:off + size] = number.to_bytes(size, "little")
    else:
        raise ValueError(f"unknown edit type {kind!r}")


def patch_project(project_path: Path) -> int:
    project = json.loads(project_path.read_text(encoding="utf-8"))
    map_id = project["map"]
    src = DATA_DIR / "packs" / "level3d" / map_id / "level3d.bxon"
    raw = bytearray(src.read_bytes())
    edits = project.get("edits", [])
    for edit in edits:
        off = int(edit["offset"], 16)
        write_edit(raw, off, edit)
    data = bytes(raw)
    ops = project.get("ops") or []
    if ops:
        from tools import level_records

        data, _ = level_records.apply_ops(data, ops)
    out = OUT_DIR / map_id / "level3d.patched.bxon"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(data)
    print(f"Wrote {out} ({len(edits)} float edits, {len(ops)} record ops, size unchanged={len(data) == src.stat().st_size})")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    sub = ap.add_subparsers(dest="command", required=True)
    sub.add_parser("list")
    p_exp = sub.add_parser("export")
    p_exp.add_argument("--limit", type=int)
    p_exp.add_argument("--only")
    p_exp.add_argument("--all", action="store_true")
    p_patch = sub.add_parser("patch")
    sub.add_parser("donors")
    p_patch.add_argument("project", type=Path)
    args = ap.parse_args()
    if args.command == "list":
        for map_id in map_ids():
            print(map_id)
        return 0
    if args.command == "donors":
        return export_donors()
    if args.command == "export":
        return export_maps(args.limit, args.only)
    if args.command == "patch":
        return patch_project(args.project)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
