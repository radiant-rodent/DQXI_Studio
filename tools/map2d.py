#!/usr/bin/env python3
"""2D-mode maps and sprites: decode, render and export for the Level Editor's 2D view.

The 3DS version has a full second set of maps for the 2D mode (the 16-bit style view chosen at the priest).
They are separate from the 3D data and were never exported before:

``2d/bg/<level>/<level>.bch``  textures only (no meshes, so the model converter skipped them):
    ``<level>_rgb_<time>`` = the opaque ground tile sheet, ``<level>_rgba_<time>`` = the overlay sheet with alpha,
    for time = daytime / evening / night / morning (a 16x16 placeholder when the map has no such variant).

``2d/bg/<level>/<level>.chp``  "CHIP" container (parser: symbols.json, Field2D CHIP loader). Header at +0: magic,
    file size, BOM, u16 section count at +0xC, section table (absolute u32 offsets) at +0x18. Each section =
    0x28-byte header {u16 header size, u16 flags, u32 payload size, char name[0x20]} + payload. Sections: Header,
    Areas, AnimRGBA, AnimData, CharacterDepth, Name, BlockData00 (itself holding BlockInfo, Layers, ChipInfos,
    Indices, Geography). Decoded here (verified by rendering b001_101a, b002_101a, b011_001a):

    BlockInfo (u16 words) w[2], w[3] = map size in pixels; base grid = 16 px cells starting at cell (w[12], w[14]),
              w[20] columns (= w[16] - w[12] + 1), rows = w[18] - w[14] + 1; overlay grid = 8 px cells starting at
              cell (w[13], w[15]), w[21] columns, rows = w[19] - w[15] + 1. The base origin is (0, 0) in all but 7
              maps (m006_001a Cobblestone Falls starts at row 6, f002_102a at (10, 10)); ignoring it shifts the ground.
    ChipInfos 6-byte records: u8 column, u8 row of the tile in its sheet, u8 ? (0), u8 depth (exported as the
              chip's "attribute"), u8 animation, u8 flags. Depth, measured from the GPU draws (tools/emu/depth2d_probe.py):
              every chip and sprite is depth-tested, larger in front; a chip's depth is its top + 12 + 8 * depth px,
              a character's its sprite top + 104 + (sprite top on screen) / 8, so depth <= 11 stays under characters
              (floors, carpets, house fronts), >= 16 covers them (pews, candle stands, roofs, battlements); the maps
              leave 12..25 unused. A character sprite is drawn from x * 8 with its bottom edge at y * 8 + 8.  Base cells use 16x16 tiles of the rgb sheet, overlay cells 8x8 tiles of the rgba sheet.
    Indices   u16 chip ids, one block per layer: one or two 16 px base layers (rgb sheet; the first is complete and
              chip 0 is a real tile, the map's most common ground; a second one, in 28 of 485 maps such as Mount
              Zellanda, uses 0xFFFF = empty), then the 8 px overlay layers (rgba sheet, 0xFFFF = empty).
    Layers    u32 start offset of every layer in Indices. Entries past the data / out of order are junk, and
              m014_002a's list stops early, so ChipMap also cuts blocks by their length.

``level2d/<level>/level2d.bxon``  the 2D objects. Same container idea as level3d (docs/reference/LEVEL_FORMAT.md):
    root +0x34 = array of 16-byte entries, each +0x04 -> 804-byte container(s) whose fields are record arrays.
    Coordinates are in 8 px units (the priest of b002_101a stands behind the altar at (41, 37)).
        +0xD8 / +0xE0 / +0xF8  60-byte actors: u16 entity id +0x20, x +0x22, y +0x24, u16 +0x26 (facing / flags)
        +0xC0  36-byte triggers: x +0x10, y +0x12, width +0x14, height +0x16 (cells)
        +0x50  28-byte exits: u32 +0x10 = (locator << 16) | destination map id (same word as the 3D exit)
        +0x178 20-byte points: x +0x04, y +0x06
        +0x300 20-byte points: x +0x02, y +0x04
    An actor id is a row of the region's ``npc_list`` (like 3D): word 10 indexes ``gamecmn/res_model2d``'s names,
    the low byte of word 12 is the variant letter -> ``2d/model/<name><variant>.bch`` (2,975 of 2,980 rows resolve).

        gimmicks (chest, pot, door, drawer, signboard, book, bookshelf, sparkly spot): see GIMMICKS below
``level2d/<level>/leveldmap.bxon``  the walk grids (2D collision), see ``collision``.

``2d/model/<name>/<name>.bch``  one sprite sheet per character (e.g. a0001a: 128x32, eight 16x32 frames).

Outputs (``python tools/map2d.py export``):
    game_assets/textures/2d_maps/<level>_<time>.png    rendered maps (also listed in the Textures panel, pack "2d_maps")
    (sprite sheets: game_assets/textures/2d_sprites/, written by tools/export_bch_assets.py)
    game_assets/maps/<level>/scene2d.json              2D objects and walk grids for the Level Editor's 2D view
    game_assets/maps2d/<level>/                        chipmap.json, indices.bin, tile sheets: the editable tile map
    game_assets/maps/sprites2d.json                    region -> actor id -> sprite name

    python tools/map2d.py render b011_001a out.png [--time night]
"""
from __future__ import annotations

import argparse
import functools
import json
import re
import struct
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

DATA = ROOT / "game_data" / "packs"
BG = DATA / "2d" / "bg"
MODELS2D = DATA / "2d" / "model"
OUT_MAPS = ROOT / "game_assets" / "textures" / "2d_maps"
SCENES = ROOT / "game_assets" / "maps"
OUT_TILES = ROOT / "game_assets" / "maps2d"  # per background: chipmap.json, indices.bin, rgb_<time>.png, rgba_<time>.png
TIMES = ("daytime", "evening", "night", "morning")

ACTOR_ARRAYS = ("+0xD8", "+0xF8")

# Party layouts (camps and party scenes, 77 levels): +0xE0 60-byte records, one per party member, NOT NPC actors
# (reading them as actors gave every one x = 0 and a pointer as y). u16 slot +0x28, u8 player id +0x2A (1 Erik,
# 2 Veronica, 3 Serena, 4 Sylvando, 5 Jade, 6 Rab, 7 Hendrik: GetPlayerID, the camp script's "7 = Graig"), u16 x +0x2C,
# y +0x2E, facing +0x30. Sprite p{id:02}01 (p0701 = Hendrik's purple armour). Each layout also has two +0xF0 36-byte
# records: x +0x10, y +0x12, kind +0x18: 2 = forge (sits on the camp's anvil tiles), 4 = horse; classes
# GmBlacksmithStand2DActor / GmHorse2D. The camp script (script/camp OnPreSetupLevel) enables ONE layout at random:
# level work 10/11/12 (13/14/15 after global flag 418) + 19 when Hendrik is in the party.
PARTY_NAMES = {1: "Erik", 2: "Veronica", 3: "Serena", 4: "Sylvando", 5: "Jade", 6: "Rab", 7: "Hendrik",
               27: "Serena (story variant)"}
# id 27 always stands on Serena's own spot in the same layout (a later-story Serena; which sprite the game uses is
# not traced, so her usual one is shown)
PARTY_SPRITES = {27: "p0301a"}
# kind -> (label, sprite): g0536a is the Fun-sized Forge sheet, a0001a the white horse
CAMP_PROPS = {2: ("Forge", "g0536a"), 4: ("Horse", "a0001a")}

# 2D monster zone: +0x00 48-byte records, the 2D twin of the 3D 88-byte zone (docs/reference/ENCOUNTERS.md): three
# {u32 count, u32 self-relative pointer} lists at +0x00/+0x08/+0x10 of 12-byte entries {u32 encounter A, u32 B,
# u8 condition, 3 pad} = story phases 1..3 (ids start x0/x1/x2 like 3D), rect x, y, w, h u16 at +0x18 in 8 px cells,
# u8 +0x20 (10 / 5, unknown: density?). 1,410 zones in 210 levels; every id is an encount_table key.

# 2D gimmicks (interactable objects). array -> (record size, label, sprite-type offset, x offset, y offset, drop-row offset).
# The sprite type is an index into gamecmn/res_model2d's names (g0030 = chest ...), like an actor's npc_list word 10.
# A drop row is a row of fieldcmn/fixed_drop_param, the same number the level's 3D record carries (b011_001a: chests 38,
# 39, 683 in both level2d +0x110 and level3d +0x230; pots 48 in +0x120 and 3D +0x240). Sparkle ids are rows of
# equal to the 3D +0x2E0 ids (d007_001a: 400..408 in both). The 3D record is a TOCKLE spot (emulator 2026-11-16: drawn
# as a coloured Tockle; class GmSpiritGenerator2DGlitter in 2D), not a sparkly spot as first assumed; the item shown
# from glitter_drop_param for these ids is therefore unproven. The real sparkly spot is level2d +0x168 (28 bytes,
# glitter row at +0x12) = level3d +0x298 (24 bytes, row at +0x10); the 3D one is emulator-proven (sparkle + item).
GIMMICKS = {
    "+0x110": (28, "Treasure chest", 0x0A, 0x0E, 0x10, 0x0C),
    "+0x120": (28, "Pot", 0x0A, 0x0C, 0x0E, 0x12),
    "+0x128": (48, "Door", 0x1A, 0x1C, 0x1E, None),
    "+0x130": (48, "Double door", 0x1A, 0x1C, 0x1E, None),
    "+0x138": (48, "Gate", 0x1A, 0x1C, 0x1E, None),
    "+0x140": (28, "Dresser", 0x0A, 0x0E, 0x10, 0x0C),
    "+0x148": (28, "Wardrobe", 0x0A, 0x0E, 0x10, 0x0C),
    "+0x150": (28, "Drawer", 0x0A, 0x0E, 0x10, 0x0C),
    "+0x158": (36, "Signboard", 0x12, 0x14, 0x16, None),
    "+0x160": (28, "Object", 0x0A, 0x0C, 0x0E, None),
    "+0x168": (28, "Sparkly spot", None, 0x0A, 0x0C, None),   # w, h at +0x0E / +0x10, glitter row at +0x12
    "+0x170": (36, "Bookshelf", None, 0x14, 0x16, None),
    "+0x280": (40, "Tockle spot", None, 0x12, 0x14, None),
}
DOOR_ARRAYS = ("+0x128", "+0x130", "+0x138")
OBJECT_NAMES = {"g0055": "Book", "g0050": "Signboard", "g0561": "Ornate chest"}

# editable u16 fields per record kind: name -> offset inside the record
FIELDS = {
    "actor": {"entity_id": 0x20, "x": 0x22, "y": 0x24},
    "trigger": {"x": 0x10, "y": 0x12, "w": 0x14, "h": 0x16},
    # +0x178 effect: +0 u16 = 0xFF | variant << 8 (sheet letter a + variant), +2 sprite id, +0x0A draw level, +0x0C time
    "effect": {"head": 0x00, "sprite_id": 0x02, "x": 0x04, "y": 0x06, "level": 0x0A, "time": 0x0C},
    "point300": {"x": 0x02, "y": 0x04},
}


# --------------------------------------------------------------------------- CHIP container
def chp_sections(d: bytes) -> dict[str, tuple[int, int, int]]:
    """name -> (payload offset, payload size, flags); children of BlockData00 as 'BlockData00/<name>'."""
    out: dict[str, tuple[int, int, int]] = {}

    def header(at: int):
        hs, fl, ps = struct.unpack_from("<HHI", d, at)
        name = d[at + 8:at + 0x28].split(b"\0")[0].decode("ascii", "replace")
        return hs, fl, ps, name

    count = struct.unpack_from("<H", d, 0xC)[0]
    for i in range(count):
        at = struct.unpack_from("<I", d, 0x18 + 4 * i)[0]
        hs, fl, ps, name = header(at)
        out[name] = (at + hs, ps, fl)
        if name.startswith("BlockData"):
            # a nested CHIP-like block: its own section table at +0xC/+0x18 relative to the payload
            base = at + hs
            sub = struct.unpack_from("<H", d, base + 0xC)[0]
            for k in range(sub):
                rel = struct.unpack_from("<I", d, base + 0x18 + 4 * k)[0]
                h2, f2, p2, n2 = header(base + rel)
                out[f"{name}/{n2}"] = (base + rel + h2, p2, f2)
    return out


def chp_blocks(data: bytes) -> tuple[list[str], int, tuple[int, int]]:
    """(BlockDataNN names, floor count, map size in px) from the Header section (payload u16s: +0x10 cell sizes 16, 8,
    16, 8; +0x18 width, height; +0x1C floors; +0x1E block count). One floor with several blocks = a map cut into
    chunks (the world maps w001_*: 437 blocks of 256x256 px, each BlockInfo gives its pixel origin at w[0], w[1] and
    absolute cell origins); several floors = one full-size block per floor (b002_111a: 3, b011_101a: 2), floor 0
    is the one shown."""
    s = chp_sections(data)
    blocks = sorted((k for k in s if k.startswith("BlockData") and "/" not in k), key=lambda k: int(k[9:]))
    h = s["Header"][0]
    width, height, floors = struct.unpack_from("<3H", data, h + 0x18)
    return blocks, floors, (width, height)


class ChipMap:
    def __init__(self, data: bytes, block: str = "BlockData00"):
        s = chp_sections(data)
        bi_off = s[f"{block}/BlockInfo"][0]
        w = struct.unpack_from("<24H", data, bi_off)
        self.block = block
        self.width, self.height = w[2], w[3]
        self.base_x, self.base_y = w[12], w[14]
        self.base_cols = w[20]
        self.base_rows = w[18] - w[14] + 1
        self.ov_x, self.ov_y = w[13], w[15]
        self.ov_cols = w[21]
        self.ov_rows = w[19] - w[15] + 1
        co, cn, _ = s[f"{block}/ChipInfos"]
        self.chips = [data[co + 6 * i:co + 6 * i + 6] for i in range(cn // 6)]
        io, isz, _ = s[f"{block}/Indices"]
        ids = struct.unpack_from(f"<{isz // 2}H", data, io)
        base = self.base_cols * self.base_rows
        size = self.ov_cols * self.ov_rows
        # Layers = u32 start offsets (in ids) of each layer; trailing entries past the data or out of order are junk
        # (b002_101a's 4th entry, d017_003a's last two) and m014_002a's list stops early, so every block is then cut
        # into base-sized (16 px) and overlay-sized (8 px) layers by its length.
        lo, lsz, _ = s[f"{block}/Layers"]
        starts: list[int] = []
        for o in struct.unpack_from(f"<{lsz // 4}I", data, lo):
            if o >= len(ids) or (starts and o <= starts[-1]):
                break
            starts.append(o)
        if not starts or starts[0] != 0:
            starts = [0, base]
        self.base_layers: list[tuple] = []
        self.overlays: list[tuple] = []
        self.layer_starts: list[tuple[str, int]] = []  # ("base" | "overlay", first index in Indices), draw order
        self.ids = ids
        for a, b in zip(starts, starts[1:] + [len(ids)]):
            # base layers come first; a block may hold several layers when the offset list is short
            if not self.overlays and b - a >= base and (b - a == base or (size and (b - a - base) % size == 0)):
                self.base_layers.append(ids[a:a + base])
                self.layer_starts.append(("base", a))
                a += base
            while size and b - a >= size:
                self.overlays.append(ids[a:a + size])
                self.layer_starts.append(("overlay", a))
                a += size
        if not self.base_layers:
            self.base_layers = [ids[:base]]
            self.layer_starts.insert(0, ("base", 0))
        self.base = self.base_layers[0]

    def info(self) -> dict:
        return {
            "width": self.width,
            "height": self.height,
            "base_grid": [self.base_x, self.base_y, self.base_cols, self.base_rows, 16],
            "overlay_grid": [self.ov_x, self.ov_y, self.ov_cols, self.ov_rows, 8],
            "overlay_layers": len(self.overlays),
            "chips": len(self.chips),
            "chunks": getattr(self, "chunks", 1),
        }


def transform(tile, flags: int):
    """ChipInfo byte 5 bits 0x0E pick one of the 8 tile orientations (0x10 marks overlay chips). Not independent flip
    bits: a lookup.

        0 none   2 rotate 90 ccw   4 rotate 180   6 rotate 90 cw
        8 mirror 10 vertical flip  12 transpose   14 anti-diagonal flip (transverse)

    Derived from the b002_101a carpet, where sheet tile (4,2) is the corner (dark seam top + left) and (5,2) the edge
    (seam top) and the seam must face outwards (user check): flag 2 edge -> seam left and corner -> bottom+left,
    4 corner -> bottom+right, 6 corner -> top+right, 10 edge -> bottom, 14 edge -> right. Flag 8 alone is the mirror
    (mirrored overlay chips list their sheet columns in swapped pairs, b002_101a chips 71/72 = columns 45/44; the
    church windows only come out symmetric with it). No "three independent bits" encoding satisfies all of these;
    flag 12 was settled by matching tile edges against unflagged neighbours across 81 maps (transpose 4, mirror 1).
    Earlier guesses (rot270 / transverse for bit 0x02, mirror-then-rotate) each left some carpet sides wrong."""
    from PIL import Image

    op = {
        2: Image.Transpose.ROTATE_90,
        4: Image.Transpose.ROTATE_180,
        6: Image.Transpose.ROTATE_270,
        8: Image.Transpose.FLIP_LEFT_RIGHT,
        10: Image.Transpose.FLIP_TOP_BOTTOM,
        12: Image.Transpose.TRANSPOSE,
        14: Image.Transpose.TRANSVERSE,
    }.get(flags & 0x0E)
    return tile.transpose(op) if op is not None else tile


def sheets(level: str) -> dict[str, "object"]:
    from tools.model_tool import BchParser

    path = BG / level / f"{level}.bch"
    return dict(BchParser(path.read_bytes(), source_path=path).extract_textures())


def render(level: str, time: str = "daytime", tex: dict | None = None):
    from PIL import Image

    raw = (BG / level / f"{level}.chp").read_bytes()
    blocks, floors, size = chp_blocks(raw)
    chunked = floors == 1 and len(blocks) > 1
    maps = [ChipMap(raw, b) for b in (blocks if chunked else blocks[:1])]
    cm = maps[0]
    if chunked:  # the whole map: report its full size, not the first chunk's
        cm.width, cm.height = size
        cm.chunks = len(maps)
    tex = tex or sheets(level)
    rgb = tex.get(f"{level}_rgb_{time}")
    rgba = tex.get(f"{level}_rgba_{time}")
    if rgb is None or rgb.width <= 16:  # placeholder: this time of day uses the daytime sheets
        rgb = tex.get(f"{level}_rgb_daytime")
        rgba = tex.get(f"{level}_rgba_daytime")
    img = Image.new("RGBA", (cm.width, cm.height), (0, 0, 0, 255))
    cache: dict[tuple, object] = {}

    def tile(sheet, chip: int, size: int):
        key = (id(sheet), chip, size, part.block)  # every chunk has its own chip table
        if key not in cache:
            e = part.chips[chip] if chip < len(part.chips) else b"\0" * 6
            t = sheet.crop((e[0] * size, e[1] * size, e[0] * size + size, e[1] * size + size))
            cache[key] = transform(t, e[5])
        return cache[key]

    for part in maps:
        if rgb is not None:
            for layer in part.base_layers:
                for i, c in enumerate(layer):
                    if c != 0xFFFF:  # chip 0 is a real tile (usually the plain ground), not "empty"
                        img.paste(tile(rgb, c, 16), ((part.base_x + i % part.base_cols) * 16, (part.base_y + i // part.base_cols) * 16))
        if rgba is not None:
            for layer in part.overlays:
                for i, c in enumerate(layer):
                    if c != 0xFFFF:
                        img.alpha_composite(tile(rgba, c, 8), ((part.ov_x + i % part.ov_cols) * 8, (part.ov_y + i // part.ov_cols) * 8))
    return img, cm


# --------------------------------------------------------------------------- level2d objects
def _items(node):
    if not isinstance(node, dict) or "$array" not in node:
        return []
    items = node["items"]
    return items if isinstance(items, list) else [items]


def objects(level: str) -> list[dict]:
    from tools.bxon_struct import decode_file

    path = DATA / "level2d" / level / "level2d.bxon"
    if not path.is_file():
        return []
    raw = path.read_bytes()
    root = decode_file(path)["root"]
    out: list[dict] = []
    names, have, glitter = _gimmick_tables()
    groups = root.get("+0x34") or {}
    gbase = int(groups.get("$array", "0x0"), 16)
    gsize = groups.get("element_size", 16)
    enc_keys = None
    for gi, entry in enumerate(_items(groups)):
        # the level work id this group belongs to (scripts switch it with SetLevelWorkEnable)
        work = raw[gbase + gi * gsize + 0x0C] if gbase + gi * gsize + 0x0C < len(raw) else gi
        for container in _items(entry.get("+0x04")):
            for key, node in container.items():
                if not isinstance(node, dict) or "$array" not in node:
                    continue
                es, base = node["element_size"], int(node["$array"], 16)
                for i in range(node["count"]):
                    at = base + i * es
                    rec = raw[at:at + es]
                    obj = {"group": gi, "work": work, "array": key, "index": i, "record_offset": hex(at), "size": es}
                    layout = None
                    if key in ACTOR_ARRAYS and es == 60:
                        ident, x, y, word = struct.unpack_from("<4H", rec, 0x20)
                        obj.update(kind="actor", x=x, y=y, entity_id=ident, facing=word)
                        layout = "actor"
                    elif key == "+0xE0" and es == 60:
                        slot, player = struct.unpack_from("<HB", rec, 0x28)
                        x, y, facing = struct.unpack_from("<3H", rec, 0x2C)
                        sprite = PARTY_SPRITES.get(player, f"p{player:02d}01a")
                        obj.update(kind="actor", x=x, y=y, facing=facing, party_member=player, slot=slot,
                                   label=PARTY_NAMES.get(player, f"Party member {player}"),
                                   sprite=sprite if sprite in have else "")
                        obj["fields"] = {"x": 0x2C, "y": 0x2E}
                    elif key == "+0xF0" and es == 36:
                        x, y = struct.unpack_from("<HH", rec, 0x10)
                        kind_id = rec[0x18]
                        label, sprite = CAMP_PROPS.get(kind_id, (f"Camp object {kind_id}", ""))
                        obj.update(kind="gimmick", x=x, y=y, camp_prop=kind_id, label=label,
                                   sprite=sprite if sprite in have else "")
                        obj["fields"] = {"x": 0x10, "y": 0x12}
                    elif key == "+0x00" and es == 48:
                        if enc_keys is None:
                            from tools.map_tool import encounter_keys

                            enc_keys = encounter_keys()
                        zone = _zone2d(raw, at, enc_keys)
                        if zone is None:
                            continue
                        obj.update(zone)
                        obj["fields"] = {"x": 0x18, "y": 0x1A, "w": 0x1C, "h": 0x1E}
                    elif key == "+0xC0" and es == 36:
                        x, y, w, h = struct.unpack_from("<4H", rec, 0x10)
                        obj.update(kind="trigger", x=x, y=y, w=w, h=h)
                        layout = "trigger"
                    elif key == "+0x50" and es == 28:
                        word = struct.unpack_from("<I", rec, 0x10)[0]
                        obj.update(kind="exit", destination_map=word & 0xFFFF, locator=word >> 16)
                        obj["fields"] = {"destination_map": 0x10, "locator": 0x12}
                    elif key == "+0x178" and es == 20:
                        # a 2D effect (light rays, window glow, brazier flame ...): an animated sprite of res_model2d
                        # drawn with its .bspa animation; see effect_record() for the layout
                        obj.update(effect_record(rec))
                        layout = "effect"
                    elif key == "+0x300" and es == 20:
                        x, y = struct.unpack_from("<HH", rec, 2)
                        obj.update(kind="point", x=x, y=y)
                        layout = "point300"
                    elif key in GIMMICKS and es == GIMMICKS[key][0]:
                        _size, label, t_off, x_off, y_off, d_off = GIMMICKS[key]
                        x, y = struct.unpack_from("<H", rec, x_off)[0], struct.unpack_from("<H", rec, y_off)[0]
                        obj.update(kind="gimmick", label=label, x=x, y=y)
                        fields = {"x": x_off, "y": y_off}
                        if t_off is not None:
                            t = struct.unpack_from("<H", rec, t_off)[0]
                            stem = names[t] if t < len(names) else ""
                            obj["sprite"] = next((stem + v for v in "abcdefghijklmnopqrstuvwxyz" if stem and stem + v in have), "")
                            if key in DOOR_ARRAYS and stem:
                                # the door's look is the high byte of the u16 at +0x18 (the low byte is its gimmick id):
                                # 0 = a, 4 = e (iron cell door), 14 = o (red), 15 = p (blue) ... Proven in the emulator
                                # 2026-11-19: four doors copied into the 2D church drew g0010e, e, o and p for the
                                # bytes 0x04, 0x04, 0x0E, 0x0F; the +0x22 "door style" word did not change the sprite.
                                look = stem + chr(ord("a") + rec[0x19]) if rec[0x19] < 26 else ""
                                if look in have:
                                    obj["sprite"] = look
                                obj["look"] = rec[0x19]
                            obj["sprite_type"] = stem
                            if stem in OBJECT_NAMES:
                                obj["label"] = OBJECT_NAMES[stem]
                        if d_off is not None:
                            obj["drop_row"] = struct.unpack_from("<H", rec, d_off)[0]
                            fields["drop_row"] = d_off
                        if key == "+0x280":
                            obj["spirit_row"] = struct.unpack_from("<H", rec, 0x1C)[0]
                        if key == "+0x168":
                            # the real sparkly spot (GmGlitterPoint2DActor): same glitter row as the level's 3D +0x298
                            # record (235 matches over 130 levels)
                            row = struct.unpack_from("<H", rec, 0x12)[0]
                            obj["glitter_row"] = row
                            item = glitter[row] if row < len(glitter) else 0xFFFF
                            obj["glitter_item"] = None if item == 0xFFFF else item
                            fields["glitter_row"] = 0x12
                        if key == "+0x170":
                            # bookshelf: direct u16 item id (recipe book) at +0x1A (65535 = none), matching 3D +0x2A0 +0x3C
                            obj["book_item"] = struct.unpack_from("<H", rec, 0x1A)[0]
                            fields["book_item"] = 0x1A
                        obj["fields"] = fields
                    else:
                        continue
                    if layout:
                        obj["fields"] = FIELDS[layout]
                    out.append(obj)
    return out


def effect_record(rec: bytes) -> dict:
    """A level2d +0x178 record (20 bytes): u8 0xFF, u8 variant (sheet letter a + variant), u16 sprite id (res_model2d
    name, g0800 flame, g0801 window glow, g0850 light rays ...), u16 x, u16 y (8 px cells; the sprite's bottom centre
    is at x*8+8, y*8+8 before its .bspa offsets), u16 0x4004, u16 draw level, u16 time (high byte: 1 = day, 2 = night,
    3 = always), u16 0x4040, u32 id. Proven 2026-12-04 in the Cobblestone church (b011_105a, daytime GPU capture): the
    game drew exactly the time 0x0100 records, the rays g0850 at y*8-72 (bottom centre y*8+8, .bspa offset -16), the
    window glows g0801e at y*8-24; the 0x0200 ones (flames g0800, glows g0801a) are the night lamps."""
    names = sprite_names()
    variant, ident, x, y, _w8, level, time = struct.unpack_from("<BH5H", rec, 1)
    stem = names[ident] if ident < len(names) else f"#{ident}"
    sprite = stem + chr(ord("a") + variant) if variant < 26 else stem
    day = {1: "day", 2: "night", 3: "always"}.get(time >> 8, f"0x{time:04X}")
    return {"kind": "effect", "x": x, "y": y, "sprite": sprite, "sprite_type": stem, "sprite_id": ident,
            "variant": variant, "level": level, "time": time, "label": f"{EFFECT_NAMES.get(stem, 'Effect ' + stem)} ({day})"}


# readable names of the effect sheets (verified against their rendered PNGs)
EFFECT_NAMES = {
    "g0800": "Lamp glow", "g0801": "Small glow", "g0803": "Window glow", "g0804": "Smoke puffs", "g0805": "Smoke puffs",
    "g0806": "Lamp glow", "g0808": "Water shimmer", "g0809": "Water shimmer", "g0810": "Falling water", "g0811": "Lamp glow",
    "g0812": "Lamp glow", "g0813": "Small glow", "g0814": "Window glow", "g0815": "Red glow", "g0816": "Statue glow",
    "g0817": "Windmill", "g0818": "Smoke column", "g0819": "Dust clouds", "g0820": "Window light", "g0821": "Stained glass",
    "g0823": "Rift spark", "g0824": "Rift spark", "g0825": "Dark fissure", "g0826": "Dark fissure", "g0827": "Dark fissures",
    "g0828": "Dark fissures", "g0829": "Dark fissure", "g0830": "Dark fissures", "g0831": "Rift spark", "g0832": "Light orb",
    "g0833": "Glowing eyes", "g0834": "Glowing eyes", "g0835": "Mist", "g0836": "Mist", "g0837": "Light beam", "g0838": "Darkness",
    "g0839": "Tall light rays", "g0840": "Sun glow", "g0841": "Window glow", "g0842": "Window glow",
    "g0843": "Grated window light", "g0844": "Grated window light", "g0845": "Colour wash",
    "g0849": "Light rays", "g0850": "Light rays", "g0851": "Glow shaft", "g0852": "Glow shaft",
    "g0853": "Glow shaft", "g0854": "Light rays", "g0855": "Diagonal light beam", "g0856": "Clouds", "g0857": "Gears",
    "g0859": "Light beam", "g0860": "Colour wash", "g0861": "Colour wash",
}


def _zone2d(raw: bytes, off: int, keys: set[int]) -> dict | None:
    """A 2D monster zone (+0x00, 48 bytes) with its encounter lists as editor props, named like map_tool's 3D ones so
    the Inspector's Monsters section reads them. None when a list does not hold encount_table ids."""
    props = []
    for phase, so in enumerate((0x00, 0x08, 0x10), 1):
        count, ptr = struct.unpack_from("<II", raw, off + so)
        if count == 0:
            continue
        base = off + so + 4 + ptr
        if count > 40 or base + 12 * count > len(raw):
            return None
        for j in range(count):
            e = base + 12 * j
            a, b = struct.unpack_from("<II", raw, e)
            if any(v != 0xFFFFFFFF and v not in keys for v in (a, b)):
                return None
            tag = f"story {phase}" + (f" #{j + 1}" if count > 1 else "")
            hint = f"encounter id (row +0x5C of gamecmn/encount_table), list +0x{so:02X} entry {j}; 4294967295 = none"
            props += [
                {"name": f"{tag} \u00b7 A", "offset": f"0x{e:X}", "type": "u32", "value": a, "editable": True, "hint": hint},
                {"name": f"{tag} \u00b7 B", "offset": f"0x{e + 4:X}", "type": "u32", "value": b, "editable": True,
                 "hint": hint + ". B instead of A when the spawn flag is 1 (as in 3D; unproven)"},
                {"name": f"{tag} \u00b7 when", "offset": f"0x{e + 8:X}", "type": "u8", "value": raw[e + 8], "editable": True,
                 "hint": "condition bits (as in 3D)"},
            ]
    if not props:
        return None
    x, y, w, h = struct.unpack_from("<4H", raw, off + 0x18)
    return {"kind": "monster_zone", "x": x, "y": y, "w": w, "h": h, "props": props}


def glitter_rows() -> list[int]:
    """fieldcmn/glitter_drop_param: u16 item id per row (0xFFFF = drawn from the area's material table)."""
    raw = (DATA / "fieldcmn" / "glitter_drop_param.bxon").read_bytes()
    count = struct.unpack_from("<I", raw, 0x20)[0]
    return [struct.unpack_from("<H", raw, 0x2C + 4 * i)[0] for i in range(count)]


# --------------------------------------------------------------------------- collision (leveldmap.bxon)
def collision(level: str) -> list[dict]:
    """The walk grids of ``level2d/<level>/leveldmap.bxon`` (LevelDMapBin).

    root -> array of 60-byte entries: u32 cell count +0x00, -> cells +0x04 (2 bytes per cell), -> 12-byte 3D positions
    of the cell corners +0x08 ((w+1)*(h+1) of them: the same grid is what maps a 2D cell to its 3D place), and the
    rectangle x, y, w, h in 8 px cells at +0x30. Cell byte 0 is a flag set: 1 = blocked (b002_105a: the outer walls,
    the divider, the bed and the door gap of the house match the picture exactly); 2..128 are other marks (stairs,
    counters ...; not decoded). Byte 1 is 0xFF or a small number (a zone id: the bed is 4). Levels with bridges or
    several floors have several grids. Not emulator-tested.
    """
    path = DATA / "level2d" / level / "leveldmap.bxon"
    if not path.is_file():
        return []
    d = path.read_bytes()
    out = []
    try:
        count = struct.unpack_from("<I", d, 0x3C)[0]
        base = 0x40 + struct.unpack_from("<I", d, 0x40)[0]
        for e in range(count):
            at = base + 60 * e
            n = struct.unpack_from("<I", d, at)[0]
            x, y, w, h = struct.unpack_from("<4H", d, at + 0x30)
            if not n or w * h != n:
                continue
            ref = at + 4 + struct.unpack_from("<I", d, at + 4)[0]
            cells = d[ref:ref + 2 * n]
            out.append({"index": e, "x": x, "y": y, "w": w, "h": h, "offset": ref,
                        "flags": cells[0::2].hex(), "zones": cells[1::2].hex()})
    except struct.error:
        return []
    return out


def _align4(buf: bytearray) -> None:
    rem = len(buf) & 3
    if rem:
        buf.extend(b"\x26" * (4 - rem))


def _dmap_grid0_transform(data: bytes, base: int, count: int):
    """Linear mapping (cx, cy) -> (vx, vy, vz) inferred from the first non-trivial grid's 3D vertex array."""
    for e in range(count):
        at = base + 60 * e
        n = struct.unpack_from("<I", data, at)[0]
        vcnt = struct.unpack_from("<I", data, at + 8)[0]
        x, y, w, h = struct.unpack_from("<4H", data, at + 0x30)
        if n > 1 and w >= 2 and h >= 2 and vcnt == (w + 1) * (h + 1):
            voff = at + 12 + struct.unpack_from("<I", data, at + 12)[0]
            if voff + 12 * vcnt <= len(data):
                v00 = struct.unpack_from("<3f", data, voff)
                v10 = struct.unpack_from("<3f", data, voff + 12)
                v01 = struct.unpack_from("<3f", data, voff + 12 * (w + 1))
                dx = (v10[0] - v00[0], v10[1] - v00[1], v10[2] - v00[2])
                dy = (v01[0] - v00[0], v01[1] - v00[1], v01[2] - v00[2])
                return (x, y, v00, dx, dy)
    return (0, 0, (0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 0.0, 1.0))


def apply_dmap(
    raw: bytes,
    cells: list[dict],
    grid_edits: list[dict] | None = None,
    new_grids: list[dict] | None = None,
) -> bytes:
    """Apply 2D collision edits to `leveldmap.bxon`:
    - `cells`: [{"offset": file offset of the cell's flag byte, "value": 0..255}]
    - `grid_edits`: [{"index": grid idx, "x", "y", "depth", "grid_type", "sub", "from_depth", "to_depth"}]
    - `new_grids`: newly added ladders, stairs, rope/rooftop floors, or drop ledges (rebuilds the grid table).
    """
    data = bytearray(raw)
    for c in cells:
        off, value = int(c["offset"]), int(c["value"])
        if not 0 <= off < len(data) or not 0 <= value <= 0xFF:
            raise ValueError(f"collision edit {c} is outside leveldmap.bxon")
        data[off] = value

    count = struct.unpack_from("<I", data, 0x3C)[0]
    base = 0x40 + struct.unpack_from("<I", data, 0x40)[0]

    for ge in grid_edits or []:
        idx = int(ge["index"])
        if not 0 <= idx < count:
            raise ValueError(f"grid_edit index {idx} out of range (0..{count})")
        at = base + 60 * idx
        if "depth" in ge and ge["depth"] is not None:
            struct.pack_into("<H", data, at + 0x2E, int(ge["depth"]) & 0xFFFF)
        if "x" in ge and ge["x"] is not None:
            struct.pack_into("<H", data, at + 0x30, int(ge["x"]) & 0xFFFF)
        if "y" in ge and ge["y"] is not None:
            struct.pack_into("<H", data, at + 0x32, int(ge["y"]) & 0xFFFF)
        if "grid_type" in ge and ge["grid_type"] is not None:
            struct.pack_into("<H", data, at + 0x38, int(ge["grid_type"]) & 0xFFFF)
        if "sub" in ge and ge["sub"] is not None:
            struct.pack_into("<H", data, at + 0x3A, int(ge["sub"]) & 0xFFFF)
        lcnt = struct.unpack_from("<I", data, at + 0x18)[0]
        if lcnt > 0 and ("from_depth" in ge or "to_depth" in ge):
            lp = at + 0x1C + struct.unpack_from("<I", data, at + 0x1C)[0]
            if lp + 4 <= len(data):
                if ge.get("from_depth") is not None:
                    struct.pack_into("<H", data, lp, int(ge["from_depth"]) & 0xFFFF)
                if ge.get("to_depth") is not None:
                    struct.pack_into("<H", data, lp + 2, int(ge["to_depth"]) & 0xFFFF)

    if not new_grids:
        return bytes(data)

    # Rebuild leveldmap.bxon with existing grids preserved verbatim + new_grids appended.
    ox, oy, v00, dx, dy = _dmap_grid0_transform(data, base, count)
    entries = []
    for e in range(count):
        at = base + 60 * e
        hdr = bytearray(data[at:at + 60])
        c0, p0, c1, p1, c2, p2, c3, p3 = struct.unpack_from("<8I", hdr, 0)
        b_cells = bytes(data[at + 4 + p0:at + 4 + p0 + 2 * c0]) if c0 else b""
        b_verts = bytes(data[at + 12 + p1:at + 12 + p1 + 12 * c1]) if c1 else b""
        b_link = bytes(data[at + 28 + p3:at + 28 + p3 + 8 * c3]) if c3 else b""
        entries.append((hdr, b_cells, b_verts, b_link))

    for ng in new_grids:
        gx, gy = int(ng["x"]), int(ng["y"])
        gw, gh = int(ng["w"]), int(ng["h"])
        n = gw * gh
        fl = bytes.fromhex(ng["flags"])
        zn = bytes.fromhex(ng.get("zones") or ("ff" * n))
        if len(fl) != n or len(zn) != n:
            raise ValueError(f"new_grid cell data mismatch: expected {n}, got {len(fl)}/{len(zn)}")
        b_cells = bytearray(2 * n)
        b_cells[0::2] = fl
        b_cells[1::2] = zn
        vcnt = (gw + 1) * (gh + 1)
        b_verts = bytearray()
        for row in range(gh + 1):
            for col in range(gw + 1):
                rx = (gx + col) - ox
                ry = (gy + row) - oy
                vx = v00[0] + dx[0] * rx + dy[0] * ry
                vy = v00[1] + dx[1] * rx + dy[1] * ry
                vz = v00[2] + dx[2] * rx + dy[2] * ry
                b_verts.extend(struct.pack("<3f", vx, vy, vz))
        fd = ng.get("from_depth")
        td = ng.get("to_depth")
        has_link = fd is not None and td is not None
        b_link = struct.pack("<4H", int(fd) & 0xFFFF, int(td) & 0xFFFF, 0, 0x4040) if has_link else b""
        hdr = bytearray(60)
        struct.pack_into("<I", hdr, 0x00, n)
        struct.pack_into("<I", hdr, 0x08, vcnt)
        struct.pack_into("<I", hdr, 0x18, 1 if has_link else 0)
        struct.pack_into("<2H", hdr, 0x28, 2, 0x4000)
        struct.pack_into(
            "<8H",
            hdr,
            0x2C,
            int(ng.get("gid", len(entries))) & 0xFFFF,
            int(ng.get("depth", 0)) & 0xFFFF,
            gx & 0xFFFF,
            gy & 0xFFFF,
            gw & 0xFFFF,
            gh & 0xFFFF,
            int(ng.get("grid_type", 0)) & 0xFFFF,
            int(ng.get("sub", 0x4000)) & 0xFFFF,
        )
        entries.append((hdr, bytes(b_cells), bytes(b_verts), b_link))

    out = bytearray(data[:base])
    struct.pack_into("<I", out, 0x3C, len(entries))
    struct.pack_into("<I", out, 0x40, base - 0x40)
    table_start = len(out)
    out.extend(b"\x00" * (60 * len(entries)))
    for i, (hdr, b_cells, b_verts, b_link) in enumerate(entries):
        at = table_start + 60 * i
        if b_cells:
            _align4(out)
            struct.pack_into("<I", hdr, 0x04, len(out) - (at + 0x04))
            out.extend(b_cells)
        else:
            struct.pack_into("<I", hdr, 0x04, 0)
        if b_verts:
            _align4(out)
            struct.pack_into("<I", hdr, 0x0C, len(out) - (at + 0x0C))
            out.extend(b_verts)
        else:
            struct.pack_into("<I", hdr, 0x0C, 0)
        struct.pack_into("<2I", hdr, 0x10, 0, 0)
        if b_link:
            _align4(out)
            struct.pack_into("<I", hdr, 0x1C, len(out) - (at + 0x1C))
            out.extend(b_link)
            out.extend(b"\x26\x26\x26\x26")
        else:
            struct.pack_into("<I", hdr, 0x1C, 0)
        out[at:at + 60] = hdr
    _align4(out)
    return bytes(out)


def add_chips(raw: bytes, chips: list[list[int]]) -> bytes:
    """Append chips ([sheet column, sheet row, attribute, animation, flags]) to the map's ChipInfos.

    A section is {u16 header size, u16 padding after the payload, u32 payload size, name} + payload + padding, and the
    parser walks from one section to the next by those three numbers (Gfx_ParseChipFile). ChipInfos sits inside the
    nested BlockData00 container, so growing it by 6 bytes per chip means: new payload size and padding in its
    header, the sections behind it (Indices, Geography) move, their entries in the nested offset table and the
    nested container's size grow, and so do BlockData00's payload size and the file size in the outer header.
    Checked by re-reading every map with three chips added (`python tools/map2d.py selftest-chips`); not yet tested
    in the emulator.
    """
    if not chips:
        return raw
    d = bytearray(raw)
    count = struct.unpack_from("<H", d, 0xC)[0]
    outer = [struct.unpack_from("<I", d, 0x18 + 4 * i)[0] for i in range(count)]
    block_at = None
    for i, at in enumerate(outer):
        name = bytes(d[at + 8:at + 0x28]).split(b"\0")[0]
        if name == b"BlockData00":  # the block the editor shows; maps with stairs / floors have further blocks
            block_at = at
    if block_at is None:
        raise ValueError("no BlockData section")
    bhs = struct.unpack_from("<H", d, block_at)[0]
    base = block_at + bhs  # nested container
    ncount = struct.unpack_from("<H", d, base + 0xC)[0]
    nested = [struct.unpack_from("<I", d, base + 0x18 + 4 * k)[0] for k in range(ncount)]
    target = None
    for k, rel in enumerate(nested):
        name = bytes(d[base + rel + 8:base + rel + 0x28]).split(b"\0")[0]
        if name == b"ChipInfos":
            target = k
    if target is None:
        raise ValueError("no ChipInfos section")
    at = base + nested[target]
    hs, pad, size = struct.unpack_from("<HHI", d, at)
    add = b"".join(bytes([c[0] & 0xFF, c[1] & 0xFF, 0, c[2] & 0xFF, c[3] & 0xFF, c[4] & 0xFF]) for c in chips)
    new_size = size + len(add)
    new_pad = (-new_size) % 4
    delta = (new_size + new_pad) - (size + pad)
    end = at + hs + size
    d[end:end + pad] = add + bytes(new_pad)
    struct.pack_into("<HHI", d, at, hs, new_pad, new_size)
    for k, rel in enumerate(nested):
        if rel > nested[target]:
            struct.pack_into("<I", d, base + 0x18 + 4 * k, rel + delta)
    struct.pack_into("<I", d, base + 4, struct.unpack_from("<I", d, base + 4)[0] + delta)
    struct.pack_into("<I", d, block_at + 4, struct.unpack_from("<I", d, block_at + 4)[0] + delta)
    for i, o in enumerate(outer):
        if o > block_at:
            struct.pack_into("<I", d, 0x18 + 4 * i, o + delta)
    struct.pack_into("<I", d, 4, struct.unpack_from("<I", d, 4)[0] + delta)
    return bytes(d)


def selftest_chips() -> int:
    """Every map: three chips added must leave the layers and the old chips as they were."""
    bad = 0
    levels = sorted(q.name for q in BG.iterdir() if (q / f"{q.name}.chp").is_file())
    for level in levels:
        raw = (BG / level / f"{level}.chp").read_bytes()
        try:
            before = ChipMap(raw)
            anims_before, depth_before = chip_anims(raw)
            new_anim = [{"frames": [[8, 0, 5], [16, 0, 5]]}] if anims_before else []
            out = add_chips(add_anims(raw, new_anim), [[1, 2, 0, 0, 4], [3, 4, 0, 0, 0x18], [0, 0, 7, 0, 2]])
            after = ChipMap(out)
            anims_after, depth_after = chip_anims(out)
            if anims_after != anims_before + [{"len": 10, "frames": [[8, 0, 5], [16, 0, 5]]} for _ in new_anim] or depth_after != depth_before:
                print(f"  {level}: animations wrong after adding one")
                bad += 1
            ok = (after.ids == before.ids and after.chips[:len(before.chips)] == before.chips and len(after.chips) == len(before.chips) + 3
                  and after.layer_starts == before.layer_starts and struct.unpack_from("<I", out, 4)[0] == len(out)
                  and bytes(after.chips[-1]) == bytes([0, 0, 0, 7, 0, 2]) and chp_sections(out).keys() == chp_sections(raw).keys())
            if add_chips(raw, []) != raw:
                ok = False
        except Exception as exc:
            ok = False
            print(f"  {level}: {type(exc).__name__}: {exc}")
        if not ok:
            bad += 1
            print(f"  {level}: wrong after adding chips")
    print(f"{len(levels)} maps, {bad} problem(s)")
    return 1 if bad else 0


def apply_sheet_tiles(raw: bytes, bg: str, tiles: list[dict]) -> tuple[bytes, list[str]]:
    """Tiles drawn into free slots of a map's tile sheets in DQXI Studio (imported pictures, tiles of other maps):
    [{"kind": "rgb" | "rgba", "col", "row", "size": 16 | 8, "rgba": hex of size*size RGBA bytes}].

    Every real time-of-day sheet of that kind (``<bg>_rgb_<time>`` / ``<bg>_rgba_<time>``, wider than the 16 px
    placeholders) gets the tile at (col * size, row * size); the texture is re-encoded to its own format (RGB565 /
    RGBA5551 in all 1,064 sheets) at its own offset, so the .bch keeps its size. Returns the new bytes and the
    names of the textures written."""
    from PIL import Image

    from tools.bch_texture_patch import encode_for_info, texture_infos
    from tools.model_tool import BchParser

    images = dict(BchParser(raw).extract_textures())
    out = bytearray(raw)
    done: list[str] = []
    for info in texture_infos(raw):
        name = info["name"]
        kind = next((k for k in ("rgba", "rgb") if name.lower().startswith(f"{bg}_{k}_".lower())), None)
        mine = [t for t in tiles if t.get("kind") == kind]
        if kind is None or not mine or info["width"] <= 16:
            continue
        img = images[name].convert("RGBA").copy()
        for t in mine:
            size = int(t["size"])
            if size != (16 if kind == "rgb" else 8):
                raise ValueError(f"{kind} tiles are {16 if kind == 'rgb' else 8} px, not {size}")
            px = bytes.fromhex(t["rgba"])
            if len(px) != size * size * 4:
                raise ValueError(f"tile ({t['col']}, {t['row']}): {len(px)} bytes of pixels, expected {size * size * 4}")
            x, y = int(t["col"]) * size, int(t["row"]) * size
            if x + size > img.width or y + size > img.height:
                raise ValueError(f"tile ({t['col']}, {t['row']}) lies outside the {img.width}x{img.height} sheet {name}")
            img.paste(Image.frombytes("RGBA", (size, size), px), (x, y))
        encoded, _ = encode_for_info(info, img)
        if len(encoded) > info["available"]:
            raise ValueError(f"{name}: encoded sheet is {len(encoded)} bytes, only {info['available']} available")
        out[info["offset"]:info["offset"] + len(encoded)] = encoded
        done.append(name)
    if not done:
        raise ValueError(f"no tile sheet of {bg} takes these tiles")
    return bytes(out), done


def grow_section(raw: bytes, name: str, add: bytes) -> bytes:
    """Appends bytes to the payload of a top-level .chp section (AnimRGBA, AnimData ...): its size and padding, the
    offsets of the sections behind it and the file size follow (the same walk as add_chips one level up)."""
    if not add:
        return raw
    d = bytearray(raw)
    count = struct.unpack_from("<H", d, 0xC)[0]
    outer = [struct.unpack_from("<I", d, 0x18 + 4 * i)[0] for i in range(count)]
    at = next((o for o in outer if bytes(d[o + 8:o + 0x28]).split(b"\0")[0] == name.encode()), None)
    if at is None:
        raise ValueError(f"no {name} section")
    hs, pad, size = struct.unpack_from("<HHI", d, at)
    new_size = size + len(add)
    new_pad = (-new_size) % 4
    delta = (new_size + new_pad) - (size + pad)
    end = at + hs + size
    d[end:end + pad] = add + bytes(new_pad)
    struct.pack_into("<HHI", d, at, hs, new_pad, new_size)
    for i, o in enumerate(outer):
        if o > at:
            struct.pack_into("<I", d, 0x18 + 4 * i, o + delta)
    struct.pack_into("<I", d, 4, struct.unpack_from("<I", d, 4)[0] + delta)
    return bytes(d)


def add_anims(raw: bytes, anims: list[dict]) -> bytes:
    """Appends chip animations ({"len", "frames": [[x px, y px, duration], ...]}) to AnimRGBA / AnimData (see
    chip_anims); a chip's animation byte n then picks the n-th record (1-based), the new ones after the retail ones.
    Checked by re-reading every map (selftest-chips); not emulator-tested."""
    if not anims:
        return raw
    s = chp_sections(raw)
    if "AnimData" not in s or "AnimRGBA" not in s:
        # 85 maps have no animation sections at all (the 400 others all hold records); making them is not done
        raise ValueError("this map has no tile animation table (AnimRGBA / AnimData)")
    first = s["AnimData"][1] // 8
    data_add, rgba_add = b"", b""
    for a in anims:
        frames = [f for f in a["frames"] if len(f) >= 3]
        if not frames:
            raise ValueError("an animation needs frames")
        length = int(a.get("len") or sum(int(f[2]) for f in frames))
        rgba_add += struct.pack("<4H", length & 0xFFFF, first, len(frames), 0)
        data_add += b"".join(struct.pack("<2H2BH", int(x), int(y), 0, max(1, min(255, int(dur))), 0) for x, y, dur in frames)
        first += len(frames)
    return grow_section(grow_section(raw, "AnimData", data_add), "AnimRGBA", rgba_add)


def apply_chp(raw: bytes, tiles: list[dict], new_chips: list[list[int]] | None = None, new_anims: list[dict] | None = None) -> bytes:
    """Tile edits: [{"index": position in the CHIP's Indices section (u16 units), "value": chip id or 65535}].
    `new_anims` are appended to AnimRGBA / AnimData and `new_chips` to ChipInfos first (`add_anims`, `add_chips`);
    the tile writes themselves are same-size. A chip id must exist (after the new ones were added)."""
    raw = add_anims(raw, new_anims or [])
    raw = add_chips(raw, new_chips or [])
    s = chp_sections(raw)
    io, isz, _ = s["BlockData00/Indices"]
    co, csz, _ = s["BlockData00/ChipInfos"]
    chips = csz // 6
    # animated chips only on overlay layers (retail: 0 base-layer uses in 178 maps; a base-layer one crashed the game)
    cm = ChipMap(raw) if tiles else None
    base = [(a, a + len(layer)) for (k, a), layer in zip([x for x in cm.layer_starts if x[0] == "base"], cm.base_layers)] if cm else []
    data = bytearray(raw)
    for t in tiles:
        i, value = int(t["index"]), int(t["value"])
        if not 0 <= i < isz // 2:
            raise ValueError(f"tile index {i} is outside the map ({isz // 2} cells)")
        if value != 0xFFFF and not 0 <= value < chips:
            raise ValueError(f"chip {value} does not exist ({chips} chips)")
        if value != 0xFFFF and raw[co + 6 * value + 4] and any(a <= i < e for a, e in base):
            raise ValueError(f"tile {i}: chip {value} is animated, and animated tiles only work on overlay layers "
                             "(the game crashes on a base-layer one); paint it on an overlay layer")
        struct.pack_into("<H", data, io + 2 * i, value)
    return bytes(data)


_TABLES = None


def _gimmick_tables():
    global _TABLES
    if _TABLES is None:
        have = set()
        for base in (MODELS2D, ROOT / "game_assets" / "textures" / "2d_sprites"):
            if base.is_dir():
                have |= {q.stem if q.is_file() else q.name for q in base.iterdir()}
        _TABLES = (sprite_names(), have, glitter_rows())
    return _TABLES


# --------------------------------------------------------------------------- writing (Level Editor "Save to mod")
def apply_level2d(raw: bytes, section: dict) -> tuple[bytes, list[str]]:
    """Apply the editor's 2D changes to a level2d.bxon.

    ``section`` (the ``level2d`` part of ``editor_projects/<level>.json``)::

        {"edits": [{"offset": "0xE1E", "value": 40}],                    u16 writes into retail records
                   ({"type": "u32" | "u8"} for monster zone encounter ids)
         "ops":   [{"op": "duplicate", "offset": "0xDFC", "set": {"34": 40, "36": 37}},   copy; fields by offset in the record
                   {"op": "delete", "offset": "0x11B8"}]}

    Byte edits go first (a copied array carries them along), then the operations through tools/level_records' ``Level``
    (append-only, nothing existing moves; offsets are those of the retail file). Deleting the only record of an
    array sets the array's count to 0, which the record tool itself refuses. Move, duplicate and this delete are emulator-proven
    (tools/emu/map2d_probe.py, Cobblestone church b011_105a in 2D mode, docs/agents/EDITOR_TODO.md item 12).
    """
    from tools import level_records as lr

    notes: list[str] = []
    data = bytearray(raw)
    for e in section.get("edits") or []:
        off = int(str(e["offset"]), 16)
        # u16 record fields by default; monster zone encounter ids are u32, their condition byte u8
        fmt, top = {"u8": ("<B", 0xFF), "u16": ("<H", 0xFFFF), "u32": ("<I", 0xFFFFFFFF)}[e.get("type") or "u16"]
        if off + struct.calcsize(fmt) > len(data):
            raise ValueError(f"2D edit offset 0x{off:X} is outside the {len(data)}-byte level2d.bxon")
        value = int(e["value"])
        if not 0 <= value <= top:
            raise ValueError(f"2D edit at 0x{off:X}: {value} does not fit a {e.get('type') or 'u16'}")
        struct.pack_into(fmt, data, off, value)
    ops = section.get("ops") or []
    if not ops:
        return bytes(data), notes
    level = lr.Level(bytes(data))
    for op in ops:
        off = int(str(op["offset"]), 16)
        if op["op"] == "duplicate":
            element = level.duplicate(off)
            for rel, value in (op.get("set") or {}).items():
                struct.pack_into("<H", level.raw, element + int(rel), int(value) & 0xFFFF)
            level.refresh()
        elif op["op"] == "import":
            # a record of another level (editor Add menu): {"donor": level, "offset": in the donor, "anchor": a record
            # of this level whose layer container (group) gets it, "set": {rel: u16}}
            donor_path = DATA / "level2d" / op["donor"] / "level2d.bxon"
            if not donor_path.is_file():
                raise ValueError(f"2D donor level {op['donor']} not found")
            donor = lr.Level(donor_path.read_bytes())
            anchor = int(str(op["anchor"]), 16) if op.get("anchor") else None
            element = level.import_record(donor, off, anchor)
            for rel, value in (op.get("set") or {}).items():
                struct.pack_into("<H", level.raw, element + int(rel), int(value) & 0xFFFF)
            level.refresh()
            notes.append(f"added a copy of {op['donor']} 0x{off:X} (2D Add menu; not emulator-tested)")
        elif op["op"] == "delete":
            arr, _index = level.unit_for(off)
            if arr.count <= 1:
                struct.pack_into("<I", level.raw, arr.desc, 0)
                notes.append(f"0x{off:X} was the only record of its array: the array count was set to 0 (emulator-proven)")
                level.refresh()
            else:
                level.delete(off)
        else:
            raise ValueError(f"unknown 2D operation {op['op']!r}")
    out = level.finish()
    notes.append(f"{len(ops)} 2D record operation(s); level2d.bxon grew by {len(out) - len(raw):,} bytes")
    return out, notes


# --------------------------------------------------------------------------- sprites
@functools.lru_cache(maxsize=1)
def sprite_names() -> list[str]:
    raw = (DATA / "gamecmn" / "res_model2d.bxon").read_bytes()
    first = raw.find(b"p0001")
    return [m.group().decode() for m in re.finditer(rb"[a-z]{1,4}\d{3,5}[a-z]?", raw[max(first - 4, 0):])]


def npc_sprites() -> dict[str, list[str]]:
    """region index (as in entity_models.json level_regions) -> sprite name per actor id ('' = none)."""
    names = sprite_names()
    have = {p.name for p in MODELS2D.iterdir()} if MODELS2D.is_dir() else set()
    out: dict[str, list[str]] = {}
    for path in sorted((DATA / "param" / "region").glob("r*/npc_list.bxon")):
        number = int(path.parent.name[1:])
        raw = path.read_bytes()
        rows = []
        for k in range((len(raw) - 0x2C) // 26):
            w = struct.unpack_from("<13H", raw, 0x2C + k * 26)
            name = ""
            if w[10] < len(names):
                stem = names[w[10]]
                for variant in ("abcdefghij"[(w[12] & 0xFF) % 10], "a"):
                    if stem + variant in have:
                        name = stem + variant
                        break
            rows.append(name)
        out[str(number - 1)] = rows
    return out


def sprite_frames() -> dict[str, list[int]]:
    """sheet name -> [x, y, w, h] of its first animation frame, from ``2d/model/<sheet>/<base>.bspa``
    ("SpriteAnimationBin"). Keyframes are 24-byte records: u32 time, u16 x, y, w, h, anchor x, anchor y, u16 ?, u16 ?,
    u8 ? + "@@@" padding; the anchor is the frame centre in all but 12 of 440 files. g0535 (camp merchant stall,
    256x128 sheet) has 72x64 frames, which no guess from the sheet size gets right. 443 sheets have one; the rest
    (NPC rows of 16x32 frames, chests ...) keep the editor's size rules."""
    from PIL import Image

    out: dict[str, list[int]] = {}
    for f in sorted(MODELS2D.glob("*/*.bspa")):
        sheet = f.parent.name
        png = ROOT / "game_assets" / "textures" / "2d_sprites" / f"{sheet}.png"
        if not png.is_file():
            continue
        with Image.open(png) as im:
            W, H = im.size
        d = f.read_bytes()
        for o in range(0x40, len(d) - 24, 4):
            if d[o + 21:o + 24] != b"@@@":
                continue
            t, x, y, w, h = struct.unpack_from("<I4H", d, o)
            if t == 0 and 0 < w <= W and 0 < h <= H and x + w <= W and y + h <= H:
                out[sheet] = [x, y, w, h]
                break
    return out


def _bspa_arr(d: bytes, at: int) -> tuple[int, int]:
    n, rel = struct.unpack_from("<II", d, at)
    return n, (at + 4 + rel if n else 0)


def parse_bspa(d: bytes) -> list[dict]:
    """A .bspa (BXON "SpriteAnimationBin") as animations of layers. Arrays are (u32 count, u32 offset from the field
    + 4). Root +0x2C: animations (28 bytes: +0 layers, +8 u32 loop length in frames). Layer (68 bytes), key arrays
    of (u32 time, ...):
      +0x00 frame keys, 24 bytes: u16 x, y, w, h (rect in the sheet; w 0 = hidden), u16 pivot x, y, u16 0, u16 1, "@@@"
      +0x08 offset keys, 12 bytes: f32 x, y (px, linear)        +0x10 scale keys, 12 bytes: f32 x, y (linear)
      +0x18 order keys, 8 bytes: u8 1, u8 draw order           +0x20 alpha keys, 12 bytes: u8 blend, "@@@", f32 alpha
      +0x38 u16: 0xFFFF on the first layer, 0 on all others in every file (a parent link, not the blend mode)
    The alpha key's u8 is the layer's blend mode: 2 = additive (SRC_ALPHA + ONE), 1 = alpha-blended. GPU-measured
    2026-12-04 (tools/emu/fxblend_probe: g0850 0/1, g0849 0/1, g0820 0-4 alpha-blended / 5-9 additive, g0843, g0844,
    g0835 mist, g0801). Alpha interpolates linearly whatever the byte (captured vertex alphas 0.275 / 0.175 / 0.475
    lie between keys). "add" = the byte of the first key with alpha > 0; a layer with no alpha keys (bats, leaves)
    is alpha-blended unless sprite_anims() finds an opaque picture on black. JSON alpha keys: [t, 1 (linear), alpha].
    Times are frames (assumed 60 per second)."""
    anims = []
    n, a = _bspa_arr(d, 0x2C)
    for i in range(n):
        A = a + 28 * i
        nl, la = _bspa_arr(d, A)
        length = struct.unpack_from("<I", d, A + 8)[0]
        layers = []
        for j in range(nl):
            L = la + 68 * j

            def keys(off, size, fmt):
                k, at = _bspa_arr(d, L + off)
                return [list(struct.unpack_from(fmt, d, at + size * e)) for e in range(k)]

            frames = [
                [t, x, y, w, h, px, py, (rot & 3) | ((fx & 1) << 2) | ((fy & 1) << 3)]
                if (rot or fx or fy)
                else [t, x, y, w, h, px, py]
                for t, x, y, w, h, px, py, fx, fy, rot in keys(0x00, 24, "<I6HBB2xB")
            ]
            offset = [[t, round(x, 3), round(y, 3)] for t, _m, x, y in [[k[0], 0, k[1], k[2]] for k in keys(0x08, 12, "<Iff")]]
            scale = [[t, round(x, 3), round(y, 3)] for t, x, y in keys(0x10, 12, "<Iff")]
            order = [[t, o] for t, _v, o in keys(0x18, 8, "<IBB")]
            akeys = keys(0x20, 12, "<IB3xf")
            alpha = [[t, 1, round(v, 3)] for t, _blend, v in akeys]
            blend = next((b for _t, b, v in akeys if v > 0), akeys[0][1] if akeys else 0)
            parent = struct.unpack_from("<H", d, L + 0x38)[0]
            layer = {"frames": frames, "add": blend == 2}
            if parent != 0xFFFF and parent < nl:
                layer["parent"] = parent
            if not akeys:
                layer["blend_unknown"] = True
            for name, v in (("offset", offset), ("scale", scale), ("order", order), ("alpha", alpha)):
                if v:
                    layer[name] = v
            layers.append(layer)
        anims.append({"len": length, "layers": layers})
    return anims


def sprite_anims() -> dict[str, list[dict]]:
    """animation stem (g0850 for the sheets g0850a, g0850b ...) -> parse_bspa() of its .bspa."""
    from PIL import Image

    out: dict[str, list[dict]] = {}
    for f in sorted(MODELS2D.glob("*/*.bspa")):
        if f.stem in out:
            continue
        try:
            out[f.stem] = parse_bspa(f.read_bytes())
        except (struct.error, IndexError):
            continue
        png = ROOT / "game_assets" / "textures" / "2d_sprites" / f"{f.parent.name}.png"
        if not png.is_file():
            continue
        with Image.open(png) as im:
            sheet = im.convert("RGBA")
        for anim in out[f.stem]:
            for layer in anim["layers"]:
                fr = next((k for k in layer["frames"] if k[3] > 0 and k[4] > 0), None)
                if fr is None:
                    continue
                px = list(sheet.crop((fr[1], fr[2], fr[1] + fr[3], fr[2] + fr[4])).getdata())
                vis = [q for q in px if q[3] > 16]
                dark = sum(1 for q in vis if max(q[:3]) < 40) / max(1, len(vis))
                opaque = sum(1 for q in px if q[3] == 255) / max(1, len(px))
                if layer.pop("blend_unknown", False) and opaque > 0.5 and dark > 0.15:
                    layer["add"] = True    # no alpha keys, opaque picture on black: additive
    for anims in out.values():
        for anim in anims:
            for layer in anim["layers"]:
                layer.pop("blend_unknown", None)
    return out


def chip_anims(data: bytes) -> tuple[list[dict], list[int]]:
    """(chip animations, CharacterDepth values) of a .chp. A chip's animation byte (ChipInfos byte 4, 1-based) picks an
    AnimRGBA record (8 bytes: u16 loop length in frames, u16 first AnimData index, u16 frame count, u16 0); AnimData
    records (8 bytes: u16 x, u16 y px of the 8x8 tile in the rgba sheet, u8 0, u8 duration in frames) are its frames
    (b011_105a church braziers: 4 frames x 9 = 36). CharacterDepth: u8 per walkable level, the depth class of the
    characters (b011_105a 11, b002_101a 10): a chip with depth byte > class + 2 draws in front of them."""
    s = chp_sections(data)
    anims: list[dict] = []
    if "AnimRGBA" in s and "AnimData" in s:
        ao, asz, _ = s["AnimRGBA"]
        do, dsz, _ = s["AnimData"]
        for k in range(asz // 8):
            length, first, count, _z = struct.unpack_from("<4H", data, ao + 8 * k)
            frames = []
            for f in range(first, first + count):
                if 8 * f + 8 <= dsz:
                    x, y, _p, dur = struct.unpack_from("<2H2B", data, do + 8 * f)
                    frames.append([x, y, dur])
            anims.append({"len": length, "frames": frames})
    depth: list[int] = []
    if "CharacterDepth" in s:
        o, sz, _ = s["CharacterDepth"]
        depth = list(data[o:o + sz])
    return anims, depth


def _export_level(level: str) -> dict:
    result = {"level": level}
    try:
        tex = sheets(level)
        for time in TIMES:
            sheet = tex.get(f"{level}_rgb_{time}")
            if time != "daytime" and (sheet is None or sheet.width <= 16):
                continue
            img, cm = render(level, time, tex)
            img.save(OUT_MAPS / f"{level}_{time}.png")
            meta = {"width": img.width, "height": img.height, "format_name": f"2D map ({time})"}
            (OUT_MAPS / f"{level}_{time}.meta.json").write_text(json.dumps(meta), encoding="utf-8")
            result.setdefault("times", []).append(time)
            result["info"] = cm.info()
            # for the tile editor: the two sheets of this time of day
            out = OUT_TILES / level
            out.mkdir(parents=True, exist_ok=True)
            for kind in ("rgb", "rgba"):
                src = tex.get(f"{level}_{kind}_{time}")
                if src is not None:
                    src.convert("RGBA").save(out / f"{kind}_{time}.png")
        if result.get("info", {}).get("chunks", 1) > 1:
            # chunked world map: the tile editor handles one block only, so the 2D view shows the rendered image
            for stale in ("chipmap.json", "indices.bin"):
                (OUT_TILES / level / stale).unlink(missing_ok=True)
        elif "info" in result:
            out = OUT_TILES / level
            (out / "indices.bin").write_bytes(struct.pack(f"<{len(cm.ids)}H", *cm.ids))
            meta = {
                "format": "DQXI_CHIPMAP", "level": level, "width": cm.width, "height": cm.height,
                "base": [cm.base_cols, cm.base_rows, cm.base_x, cm.base_y], "overlay": [cm.ov_x, cm.ov_y, cm.ov_cols, cm.ov_rows],
                "layers": [{"kind": k, "start": a} for k, a in cm.layer_starts],
                # per chip: sheet column, sheet row, attribute, animation, flags (orientation in bits 0x0E, 0x10 = overlay chip)
                "chips": [[c[0], c[1], c[3], c[4], c[5]] for c in cm.chips],
            }
            meta["anims"], meta["char_depth"] = chip_anims((BG / level / f"{level}.chp").read_bytes())
            (out / "chipmap.json").write_text(json.dumps(meta, separators=(",", ":")), encoding="utf-8")
    except Exception as exc:  # reported, the export goes on
        result["error"] = f"{type(exc).__name__}: {exc}"
    return result


def bg_donors() -> dict[str, str]:
    """level -> the level whose 2D tile map (2d/bg) it shows: u16 map id at +0x0E of its 28-byte ``syscmn/level_map``
    row (0xFFFF = own map). +0x10 is the 3D room donor (tools/level_labels.py); the two differ for 85 levels, e.g.
    f003_101a -> 2D b003_103a, b005_112b -> 2D b005_108a / 3D b005_112a. 453 of the 454 non-stub levels without own
    tiles resolve to an existing map this way (p103_002a has no donor)."""
    names = json.loads((SCENES / "entity_models.json").read_text(encoding="utf-8")).get("maps", [])
    raw = (DATA / "syscmn" / "level_map.bxon").read_bytes()
    out: dict[str, str] = {}
    for i, name in enumerate(names):
        at = 0x2C + i * 28
        if not name or at + 28 > len(raw):
            continue
        d = struct.unpack_from("<H", raw, at + 0x0E)[0]
        if d < len(names) and names[d] and names[d] != name:
            out[name] = names[d]
    return out


def export(workers: int) -> int:
    OUT_MAPS.mkdir(parents=True, exist_ok=True)
    levels = sorted(p.name for p in BG.iterdir() if (p / f"{p.name}.chp").is_file())
    maps: dict[str, dict] = {}
    with ProcessPoolExecutor(max_workers=workers) as pool:
        for r in pool.map(_export_level, levels, chunksize=4):
            maps[r["level"]] = r
            if "error" in r:
                print(f"  {r['level']}: {r['error']}")
    print(f"rendered {sum('times' in r for r in maps.values())}/{len(levels)} 2D maps (sprite sheets: tools/export_bch_assets.py)")

    table = npc_sprites()
    (SCENES / "sprites2d.json").write_text(json.dumps({"format": "DQXI_SPRITES2D", "npc_sprites": table, "frames": sprite_frames(),
                                                     "anims": sprite_anims(), "names": sprite_names()}, separators=(",", ":")), encoding="utf-8")

    # 2D scene per decoded level. A level without a 2D map of its own uses its level_map donor (shared small rooms,
    # story variants), else the a/b/c/d sibling's map (like the 3D room)
    donors = bg_donors()
    written = 0
    for scene_dir in sorted(p for p in SCENES.iterdir() if (p / "scene.json").is_file()):
        level = scene_dir.name
        bg = level if level in maps and "times" in maps[level] else None
        if bg is None and donors.get(level) in maps and "times" in maps[donors[level]]:
            bg = donors[level]
        if bg is None:
            for letter in "abcd":
                sib = level[:-1] + letter
                if sib in maps and "times" in maps[sib]:
                    bg = sib
                    break
        objs = objects(level)
        if bg is None and not objs:
            continue
        doc = {
            "format": "DQXI_LEVEL2D",
            "id": level,
            "background": bg,
            "times": maps[bg]["times"] if bg else [],
            "map": maps[bg]["info"] if bg else None,
            "unit": 8,
            "source": f"game_data/packs/level2d/{level}/level2d.bxon",
            "collision": collision(level),
            "objects": objs,
        }
        (scene_dir / "scene2d.json").write_text(json.dumps(doc, indent=1), encoding="utf-8")
        written += 1
    print(f"wrote {written} scene2d.json files and game_assets/maps/sprites2d.json")
    return 0


def refresh_objects() -> int:
    """Rewrite only the "objects" of every existing scene2d.json (after a change in objects()), keeping maps and walk grids."""
    n = 0
    for path in sorted(SCENES.glob("*/scene2d.json")):
        doc = json.loads(path.read_text(encoding="utf-8"))
        doc["objects"] = objects(path.parent.name)
        path.write_text(json.dumps(doc, indent=1), encoding="utf-8")
        n += 1
    print(f"refreshed the objects of {n} scene2d.json files")
    return 0


DONOR_KINDS_2D = [  # (title, array, label) offered by the editor's 2D Add menu
    ("Character", "+0xD8", ""), ("Treasure chest", "+0x110", "Treasure chest"), ("Pot", "+0x120", "Pot"),
    ("Door", "+0x128", "Door"), ("Double door", "+0x130", "Double door"), ("Dresser", "+0x140", "Dresser"),
    ("Wardrobe", "+0x148", "Wardrobe"), ("Drawer", "+0x150", "Drawer"), ("Signboard", "+0x158", "Signboard"),
    ("Sparkly spot", "+0x168", "Sparkly spot"), ("Bookshelf", "+0x170", "Bookshelf"),
    ("Trigger area", "+0xC0", ""), ("Monster zone", "+0x00", ""),
]


def effect_donors() -> list[dict]:
    """One importable +0x178 effect record per (sprite sheet, time of day), for the 2D Add menu's Light & effects list.
    Each is checked by importing it into its own level (tools/level_records)."""
    from tools import level_records as lr

    found: dict[tuple, dict] = {}
    for f in sorted(SCENES.glob("*/scene2d.json")):
        level = f.parent.name
        try:
            objs = json.loads(f.read_text(encoding="utf-8"))["objects"]
        except (OSError, ValueError, KeyError):
            continue
        raw = None
        for o in objs:
            if o.get("kind") != "effect":
                continue
            key = (o["sprite"], o["time"] >> 8)
            if key in found:
                continue
            raw = raw or (DATA / "level2d" / level / "level2d.bxon").read_bytes()
            try:
                target = lr.Level(raw)
                off = int(o["record_offset"], 16)
                target.import_record(lr.Level(raw), off, off)
                target.refresh()
                target.finish()
            except Exception:  # noqa: BLE001 - a refusal: another record of the kind may work
                continue
            found[key] = {"title": o["label"], "sheet": o["sprite"], "level": level, "object": o}
    return [found[k] for k in sorted(found)]


def donors2d() -> int:
    """game_assets/maps/donors2d.json: one importable level2d record per kind for the 2D Add menu (each checked by
    importing it into its own level with tools/level_records)."""
    from tools import level_records as lr

    found: dict[str, dict] = {}
    for f in sorted(SCENES.glob("*/scene2d.json")):
        if len(found) == len(DONOR_KINDS_2D):
            break
        level = f.parent.name
        try:
            objs = json.loads(f.read_text(encoding="utf-8"))["objects"]
        except (OSError, ValueError, KeyError):
            continue
        raw_path = DATA / "level2d" / level / "level2d.bxon"
        if not raw_path.is_file():
            continue
        for title, array, label in DONOR_KINDS_2D:
            if title in found:
                continue
            for o in objs:
                if o.get("array") != array or (label and o.get("label") != label) or not o.get("fields"):
                    continue
                if title == "Treasure chest" and o.get("drop_row") in (None, 0xFFFF):
                    continue
                raw = raw_path.read_bytes()
                try:
                    donor = lr.Level(raw)
                    target = lr.Level(raw)
                    off = int(o["record_offset"], 16)
                    target.import_record(donor, off, off)
                    target.refresh()
                    target.finish()
                except Exception:  # noqa: BLE001 - any refusal means: try another record
                    continue
                found[title] = {"title": title, "level": level, "object": o}
                break
    effects = effect_donors()
    out = SCENES / "donors2d.json"
    out.write_text(json.dumps({"format": 1, "donors": [found[t] for t, _a, _l in DONOR_KINDS_2D if t in found],
                               "effects": effects}, indent=1, ensure_ascii=False), encoding="utf-8")
    print(f"{len(found)} of {len(DONOR_KINDS_2D)} kinds, {len(effects)} effect types -> {out}")
    return 0


def only2d() -> int:
    """game_assets/maps/only2d.json: levels that exist only in 2D mode (a stub level3d with no 3D room of its own or
    through syscmn/level_map +0x10, but a real level2d). The editor opens them in 2D."""
    names = json.loads((SCENES / "entity_models.json").read_text(encoding="utf-8")).get("maps", [])
    raw = (DATA / "syscmn" / "level_map.bxon").read_bytes()
    room = {}
    for i, name in enumerate(names):
        at = 0x2C + i * 28
        if name and at + 28 <= len(raw):
            d = struct.unpack_from("<H", raw, at + 0x10)[0]
            if d < len(names) and names[d]:
                room[name] = names[d]
    bg3 = {p.name for p in (DATA / "3d" / "bg").iterdir()}
    out = []
    for lv in sorted(p.name for p in (DATA / "level3d").iterdir()):
        l3 = DATA / "level3d" / lv / "level3d.bxon"
        l2 = DATA / "level2d" / lv / "level2d.bxon"
        if not l3.is_file() or not l2.is_file():
            continue
        if l3.stat().st_size < 400 and l2.stat().st_size > 1500 and lv not in bg3 and room.get(lv) not in bg3:
            out.append(lv)
    path = SCENES / "only2d.json"
    path.write_text(json.dumps({"format": 1, "levels": out}, indent=0), encoding="utf-8")
    print(f"{len(out)} 2D-only levels -> {path}")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    e = sub.add_parser("export")
    e.add_argument("--workers", type=int, default=8)
    r = sub.add_parser("render")
    r.add_argument("level")
    r.add_argument("out")
    r.add_argument("--time", default="daytime", choices=TIMES)
    o = sub.add_parser("objects")
    o.add_argument("level")
    sub.add_parser("selftest-chips")
    sub.add_parser("refresh-objects")
    sub.add_parser("donors2d")
    sub.add_parser("only2d")
    a = ap.parse_args()
    if a.cmd == "only2d":
        return only2d()
    if a.cmd == "donors2d":
        return donors2d()
    if a.cmd == "refresh-objects":
        return refresh_objects()
    if a.cmd == "export":
        return export(a.workers)
    if a.cmd == "render":
        img, cm = render(a.level, a.time)
        img.save(a.out)
        print(a.out, cm.info())
        return 0
    if a.cmd == "selftest-chips":
        return selftest_chips()
    if a.cmd == "objects":
        for obj in objects(a.level):
            print(obj)
        return 0
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
