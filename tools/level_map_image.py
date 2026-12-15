#!/usr/bin/env python3
"""Bottom-screen map picture of a level: read it, replace it with a PNG, generate one from collision, reset it.

docs/agents/EDITOR_LEVEL_EVENTS_PLAN.md EV2 / EV3.

Where the map lives (3D mode): ``ui/map/<level>_3d.pack`` holds ``<level>.arc`` (SARC) with ``blyt/<level>.bflyt`` and
``timg/*.bflim``. Two retail shapes:

* **simple**: one ``pic1`` pane named like the level shows the whole picture (``d020_003a``).
* **masks**: the picture is cut into ``mask_<k>`` panes (each a ``pan1`` with a ``mask_<k>_0`` ``pic1`` child that shows a
  piece of the ``<level>_mask_0`` texture atlas). ``DungeonMap`` (0x452680) uncovers them room by room; it looks the
  panes up by name, and renaming ``mask_1`` shows the whole map at once (emulator-proven).

A new picture goes into the biggest texture of the level (same size and format, so the arc keeps its layout) and is shown
by ONE pane: the simple pane, or ``mask_1``'s picture child stretched over the whole texture (``mask_1`` renamed so no fog
hides it, every other mask / floor label / exit square hidden). World to layout is ``lx = wx * scale``, ``ly = -wz * scale``
(``Ui_MapIcon_UpdateActorScreenPosition`` 0x291818); ``scale`` is float ``+0x1C`` of the level's 3D floor entry in
``ui/common_{2d,2way,3d}.pack`` ``ui_map_param.bxon``. One texel = one layout unit, so a picture centred on world
``(wx0, wz0)`` sits at ``(wx0 * scale, -wz0 * scale)``.

    python -m tools.level_map_image get <level> [--png out.png] [--mod mod]
    python -m tools.level_map_image set <level> --png map.png [--scale 3] [--center X Z] [--mod mod]
    python -m tools.level_map_image generate <level> [--no-marks] [--preview out.png] [--dry-run] [--mod mod]
    python -m tools.level_map_image reset <level> [--mod mod]

Every command prints one JSON line.

2D mode (``--mode 2d``): ``ui/map/<level>_2d.pack``, same arc shape (68 towns, castles and the world map have one; the
other levels have no 2D map of their own). Its scale is the FIRST floor array of the ui_map_param row (+0x00 / +0x04;
the 3D one is the second), and the picture sits elsewhere in the layout than the 3D one (b011_001a: 2D pane at 137, -150,
scale 1.8; 3D at -48, 107, scale 5.0). How 2D positions map onto it is not decoded, so ``set --mode 2d`` only swaps the
texture and keeps the retail pane, size and scale: a new picture drawn in the same framing as the retail one keeps the
hero marker in place. ``generate`` is 3D only.
"""
from __future__ import annotations

import argparse
import json
import math
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

UI_PACKS = ("common_2d", "common_2way", "common_3d")
STATE = ROOT / "build" / "map_image"
HIDE_PREFIXES = ("mask_", "stop_", "txt_", "Txt_", "Parts_", "area", "null_map")
FULL_NAME = "map_full"           # what mask_1 is renamed to (any name but mask_1 turns the fog off)


# ----------------------------------------------------------------------------------------------------------------- files
def map_pack_rel(level: str, mode: str = "3d") -> str:
    return f"ui/map/{level}_{mode}.pack"


def has_map(level: str, mode: str = "3d") -> bool:
    return (ROOT / "game_data" / "romfs" / map_pack_rel(level, mode)).is_file()


def _pack_bytes(level: str, mod: Path, mode: str = "3d") -> tuple[bytes, bool]:
    rel = map_pack_rel(level, mode)
    m = mod / "romfs" / rel
    if m.is_file():
        return m.read_bytes(), True
    r = ROOT / "game_data" / "romfs" / rel
    if not r.is_file():
        raise SystemExit(f"{level} has no {mode.upper()} bottom-screen map ({rel})")
    return r.read_bytes(), False


def load_arc(level: str, mod: Path, mode: str = "3d"):
    from tools import pack
    from tools.sarc_tool import SarcArchive

    raw, modded = _pack_bytes(level, mod, mode)
    p = pack.Pack.parse(raw)
    entry = next((e for e in p.entries if e.name.endswith(".arc")), None)
    if entry is None:
        raise SystemExit(f"{map_pack_rel(level, mode)} has no .arc")
    return entry.name, entry.data, SarcArchive.parse(entry.data), modded


def _members(arc) -> list[str]:
    return [n.name for n in arc.nodes]


NOT_MAP = ("icon_", "dungeon_background", "menu_map_frame", "nomap")


def layout_member(arc, level: str) -> str:
    """The level's map layout in the arc. Usually ``blyt/<level>.bflyt``, but floors and variants are named otherwise
    (``b003_001a_01``, ``b020_001b`` in ``b020_001a``'s pack, ``d007_001a_camp`` ...): then the one layout that is not an
    icon. ``nomap`` = the level has no map (the game shows "no map")."""
    names = _members(arc)
    own = f"blyt/{level}.bflyt"
    if own in names:
        return own
    lays = [n for n in names if n.startswith("blyt/") and not n[5:].startswith(NOT_MAP)]
    if not lays:
        raise SystemExit(f"{level}: this map pack has no map layout (it shows \"no map\")")
    # the closest name: same level code first, then same area
    lays.sort(key=lambda n: (not n[5:].startswith(level), not n[5:].startswith(level[:4]), n))
    return lays[0]


# ----------------------------------------------------------------------------------------------------------------- layout
def _materials(doc: dict) -> list[int | None]:
    """Texture index of each material's first texture map (mat1)."""
    sec = next((s for s in doc["raw_sections"] if s["magic"] == "mat1"), None)
    if sec is None:
        return []
    p = bytes.fromhex(sec["payload_hex"])
    n = struct.unpack_from("<H", p, 0)[0]
    out = []
    for i in range(n):
        at = struct.unpack_from("<I", p, 4 + 4 * i)[0] - 8
        flags = struct.unpack_from("<I", p, at + 36)[0]
        out.append(struct.unpack_from("<H", p, at + 40)[0] if flags & 3 else None)
    return out


def analyse(doc: dict) -> list[dict]:
    """Panes in file order with type, parent name and (for pic1) texture index."""
    from tools import layout_tool

    mats = _materials(doc)
    panes = []
    stack: list[str] = []
    last = None
    it = iter(doc["panes"])
    for sec in doc["raw_sections"]:
        m = sec["magic"]
        if m == "pas1":
            if last is not None:
                stack.append(last)
        elif m == "pae1":
            if stack:
                stack.pop()
        elif m in layout_tool.PANE_MAGICS:
            pane = next(it)
            info = {"name": pane["name"], "type": m, "parent": stack[-1] if stack else None,
                    "translate": pane.get("translate"), "size": pane.get("size"),
                    "visible": pane.get("visible", True)}
            if m == "pic1":
                p = bytes.fromhex(sec["payload_hex"])
                mi = struct.unpack_from("<H", p, 0x5C)[0]
                info["texture"] = mats[mi] if mi < len(mats) else None
                n_uv = p[0x5E] if len(p) > 0x5E else 0
                if n_uv >= 1 and len(p) >= 0x80:
                    info["uvs"] = struct.unpack_from("<8f", p, 0x60)
            panes.append(info)
            last = pane["name"]
    return panes


def pick_picture(level: str, doc: dict, arc) -> dict:
    """The pic pane + texture a new picture goes into."""
    from tools.texture_tool import bflim_info

    panes = analyse(doc)
    texs = doc.get("textures", [])
    names = set(_members(arc))

    def tex_size(ti):
        if ti is None or ti >= len(texs) or f"timg/{texs[ti]}" not in names:
            return 0
        i = bflim_info(arc.member(f"timg/{texs[ti]}"))
        return i["width"] * i["height"]

    simple = next((p for p in panes if p["type"] == "pic1" and p["name"] == level), None)
    if simple is not None:
        return {"shape": "simple", "pic": simple["name"], "holder": None, "texture": texs[simple["texture"]]}
    cands = [p for p in panes if p["type"] == "pic1" and p.get("texture") is not None and texs[p["texture"]].startswith(level)]
    if not cands:
        # a floor / variant layout showing another texture (b001_101a_ss, b010_002a, w001_001a_test ...)
        cands = [p for p in panes if p["type"] == "pic1" and p.get("texture") is not None and p["texture"] < len(texs)
                 and not texs[p["texture"]].startswith(NOT_MAP) and f"timg/{texs[p['texture']]}" in names]
    if not cands:
        raise SystemExit(f"{level}: no map picture pane found in its layout")
    best = max(tex_size(p["texture"]) for p in cands)
    big = [p for p in cands if tex_size(p["texture"]) == best]
    pic = next((p for p in big if p["name"] == "mask_1_0"), big[0])
    holder = pic["parent"] if pic["parent"] and pic["parent"] != "RootPane" else None
    return {"shape": "masks", "pic": pic["name"], "holder": holder, "texture": texs[pic["texture"]]}


# ----------------------------------------------------------------------------------------------------------------- scale
def _floor_entries(data: bytes, row: int) -> list[int]:
    """Offsets of the 3D floor entries (36 bytes) of a ui_map_param row."""
    u32 = lambda o: struct.unpack_from("<I", data, o)[0]  # noqa: E731
    if row >= u32(0x20):
        return []
    rec = ((0x24 + u32(0x24)) & 0xFFFFFFFF) + row * 24
    n, p = u32(rec + 8), u32(rec + 12)
    if not n or n > 64:
        return []
    base = (rec + 12 + p) & 0xFFFFFFFF
    return [base + 36 * f for f in range(n)]


def get_scale(level: str, mod: Path) -> float | None:
    from tools import level_settings as LS

    data = LS.ui_bytes(mod, "common_3d")
    fl = _floor_entries(data, LS.map_id(LS.level_map_bytes(mod), level))
    return struct.unpack_from("<f", data, fl[0] + 0x1C)[0] if fl else None


def get_rotation(level: str, mod: Path) -> float:
    """Map rotation in degrees (floor entry +0x20): the picture is turned by this much on the level.
    0 for most maps; 180 / -180 / -90 for a few (d019_005a, d020_001a, b022_002a ...)."""
    from tools import level_settings as LS

    data = LS.ui_bytes(mod, "common_3d")
    fl = _floor_entries(data, LS.map_id(LS.level_map_bytes(mod), level))
    return struct.unpack_from("<f", data, fl[0] + 0x20)[0] if fl else 0.0


def retail_scale(level: str) -> float | None:
    return get_scale(level, ROOT / "build" / "__no_mod__")


def write_scale(level: str, scale: float, mod: Path, work: Path) -> int:
    from tools import level_settings as LS
    from tools.export_mod import stage_member

    row = LS.map_id(LS.level_map_bytes(mod), level)
    n = 0
    for pk in UI_PACKS:
        data = bytearray(LS.ui_bytes(mod, pk))
        fls = _floor_entries(bytes(data), row)
        for fl in fls:
            struct.pack_into("<f", data, fl + 0x1C, float(scale))
            struct.pack_into("<f", data, fl + 0x20, 0.0)        # our pictures are drawn upright (north up)
        if not fls:
            continue
        out = work / f"ui_map_param_{pk}.bxon"
        out.write_bytes(bytes(data))
        stage_member(f"ui/{pk}.pack", "ui_map_param.bxon", out, mod, work_dir=work / "staged")
        n += len(fls)
    return n


# ----------------------------------------------------------------------------------------------------------------- state
def _state_path(level: str, mode: str = "3d") -> Path:
    return STATE / (f"{level}.json" if mode == "3d" else f"{level}_{mode}.json")


def read_state(level: str, mode: str = "3d") -> dict:
    try:
        return json.loads(_state_path(level, mode).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def layout_center(doc: dict, pick: dict, scale: float, rotation: float = 0.0) -> list[float] | None:
    """World (x, z) at the middle of the map picture, read back from its pane: set_picture puts the pane at
    (x * scale, -z * scale), so this works for retail maps and for maps written without a state file.
    A rotated map (floor entry +0x20) has that offset turned: world = R(rotation) * (tx / scale, -ty / scale)."""
    panes = {p["name"]: p for p in analyse(doc)}
    t = [0.0, 0.0]
    for name in (pick.get("holder"), pick.get("pic")):
        tr = (panes.get(name) or {}).get("translate") if name else None
        if tr:
            t = [t[0] + tr[0], t[1] + tr[1]]
    mx, mz = t[0] / scale, -t[1] / scale
    a = math.radians(rotation)
    return [mx * math.cos(a) - mz * math.sin(a), mx * math.sin(a) + mz * math.cos(a)]


def _mask_pieces(doc: dict, arc) -> list[dict]:
    """Visible `mask_*` pic1 panes of a retail fog-of-war map, with resolved layout centres."""
    panes = analyse(doc)
    by_name = {p["name"]: p for p in panes}
    texs = doc.get("textures", [])
    names = set(_members(arc))

    def chain(name: str):
        cur = name
        seen = set()
        while cur and cur not in seen and cur in by_name:
            seen.add(cur)
            p = by_name[cur]
            yield p
            cur = p["parent"]

    out = []
    for p in panes:
        if p["type"] != "pic1" or not p["name"].startswith("mask_"):
            continue
        ti = p.get("texture")
        if ti is None or ti >= len(texs) or f"timg/{texs[ti]}" not in names:
            continue
        sz = p.get("size")
        if not sz or sz[0] <= 0 or sz[1] <= 0:
            continue
        anc = list(chain(p["name"]))
        if not all(a.get("visible", True) for a in anc):
            continue
        cx = sum((a.get("translate") or (0.0, 0.0))[0] for a in anc)
        cy = sum((a.get("translate") or (0.0, 0.0))[1] for a in anc)
        out.append({"cx": cx, "cy": cy, "w": float(sz[0]), "h": float(sz[1]),
                    "tex": texs[ti], "uvs": p.get("uvs")})
    return out


def _composite_masks(pieces: list[dict], arc, min_x: float, max_y: float, comp_w: int, comp_h: int):
    """Assemble retail `mask_*` atlas pieces into one RGBA image in layout space."""
    from PIL import Image
    from tools.texture_tool import decode_bflim

    decoded = {}
    canvas = Image.new("RGBA", (comp_w, comp_h), (0, 0, 0, 0))
    for pc in pieces:
        tname = pc["tex"]
        if tname not in decoded:
            rgba, _ = decode_bflim(arc.member(f"timg/{tname}"))
            decoded[tname] = Image.fromarray(rgba, "RGBA")
        src = decoded[tname]
        tw, th = src.size
        uvs = pc["uvs"] or (0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0)
        u0, v0, u1, v1 = uvs[0], uvs[1], uvs[2], uvs[5]
        x0, x1 = round(min(u0, u1) * tw), round(max(u0, u1) * tw)
        y0, y1 = round(min(v0, v1) * th), round(max(v0, v1) * th)
        x0, x1 = max(0, min(tw, x0)), max(0, min(tw, x1))
        y0, y1 = max(0, min(th, y0)), max(0, min(th, y1))
        if x1 <= x0 or y1 <= y0:
            continue
        crop = src.crop((x0, y0, x1, y1))
        if u1 < u0:
            crop = crop.transpose(Image.FLIP_LEFT_RIGHT)
        if v1 < v0:
            crop = crop.transpose(Image.FLIP_TOP_BOTTOM)
        pw, ph = max(1, round(pc["w"])), max(1, round(pc["h"]))
        if crop.size != (pw, ph):
            crop = crop.resize((pw, ph), Image.BILINEAR)
        dx = round(pc["cx"] - pc["w"] / 2.0 - min_x)
        dy = round(max_y - (pc["cy"] + pc["h"] / 2.0))
        canvas.alpha_composite(crop, (dx, dy))
    return canvas


# ----------------------------------------------------------------------------------------------------------------- get
def get(level: str, mod: Path, png: Path | None = None, mode: str = "3d") -> dict:
    from PIL import Image

    from tools import layout_tool
    from tools.texture_tool import bflim_info, decode_bflim

    _arc_name, _raw, arc, modded = load_arc(level, mod, mode)
    doc = layout_tool.parse_bflyt(arc.member(layout_member(arc, level)))
    pick = pick_picture(level, doc, arc)
    tex = arc.member(f"timg/{pick['texture']}")
    info = bflim_info(tex)
    st = read_state(level, mode)
    scale = get_scale(level, mod) if mode == "3d" else None
    rotation = get_rotation(level, mod) if mode == "3d" else 0.0

    # Retail multi-room dungeon maps pack rooms into a `mask_*` atlas; composite them into
    # their layout positions so the preview and 3D floor overlay show the assembled map.
    pieces = _mask_pieces(doc, arc) if (mode == "3d" and pick["shape"] == "masks") else []
    if len(pieces) >= 2:
        min_x = min(p["cx"] - p["w"] / 2.0 for p in pieces)
        max_x = max(p["cx"] + p["w"] / 2.0 for p in pieces)
        min_y = min(p["cy"] - p["h"] / 2.0 for p in pieces)
        max_y = max(p["cy"] + p["h"] / 2.0 for p in pieces)
        width = max(1, math.ceil(max_x - min_x))
        height = max(1, math.ceil(max_y - min_y))
        center = st.get("center")
        if center is None and scale:
            mx, mz = ((min_x + max_x) / 2.0) / scale, -((min_y + max_y) / 2.0) / scale
            a = math.radians(rotation)
            center = [mx * math.cos(a) - mz * math.sin(a), mx * math.sin(a) + mz * math.cos(a)]
    else:
        width, height = info["width"], info["height"]
        center = st.get("center")
        if center is None and scale:
            center = layout_center(doc, pick, scale, rotation)

    out = {"level": level, "mode": mode, "shape": pick["shape"], "texture": pick["texture"], "width": width,
           "height": height, "format": info["format_name"],
           "scale": scale,
           "retail_scale": retail_scale(level) if mode == "3d" else None, "changed": modded, "center": center, "rotation": rotation,
           "source": st.get("source")}
    if png is not None:
        png.parent.mkdir(parents=True, exist_ok=True)
        if len(pieces) >= 2:
            _composite_masks(pieces, arc, min_x, max_y, width, height).save(png)
        else:
            rgba, _ = decode_bflim(tex)
            Image.fromarray(rgba, "RGBA").save(png)
        out["png"] = str(png)
    return out


# ----------------------------------------------------------------------------------------------------------------- set
def _fit(img, w: int, h: int):
    """Scale an image into w x h keeping its aspect, centred on transparent."""
    from PIL import Image

    img = img.convert("RGBA")
    if img.size == (w, h):
        return img
    k = min(w / img.width, h / img.height)
    small = img.resize((max(1, round(img.width * k)), max(1, round(img.height * k))), Image.LANCZOS)
    canvas = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    canvas.paste(small, ((w - small.width) // 2, (h - small.height) // 2))
    return canvas


def set_picture(level: str, png: Path, mod: Path, scale: float | None = None, center: tuple[float, float] | None = None,
                source: str = "import", mode: str = "3d") -> dict:
    if mode != "3d":
        return set_picture_2d(level, png, mod, source)
    import numpy as np
    from PIL import Image

    from tools import layout_tool
    from tools.export_mod import stage_member
    from tools.sarc_tool import build_sarc
    from tools.texture_tool import bflim_info, encode_bflim

    work = STATE / level
    work.mkdir(parents=True, exist_ok=True)
    # always start from the retail arc, so repeated sets do not stack renames
    arc_name, _raw, arc, _ = load_arc(level, ROOT / "build" / "__no_mod__")
    bflyt_name = layout_member(arc, level)
    doc = layout_tool.parse_bflyt(arc.member(bflyt_name))
    pick = pick_picture(level, doc, arc)
    tex_name = f"timg/{pick['texture']}"
    orig_tex = arc.member(tex_name)
    info = bflim_info(orig_tex)
    w, h = info["width"], info["height"]

    if scale is None:
        scale = get_scale(level, mod) or retail_scale(level) or 3.0
    if center is None:
        center = tuple(read_state(level).get("center") or (0.0, 0.0))
    cx, cy = center[0] * scale, -center[1] * scale

    img = _fit(Image.open(png), w, h)
    if info["format_name"] in ("ETC1", "RGB565", "RGB8"):          # no alpha: put the picture on the parchment tile
        bg = _parchment(w, h)
        bg.alpha_composite(img)
        img = bg
    new_tex = encode_bflim(np.array(img, dtype=np.uint8), info, footer_template=orig_tex)

    set_pane = layout_tool.set_pane_fields
    full_uv = (0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0)
    panes = analyse(doc)
    if pick["shape"] == "simple":
        set_pane(doc, pick["pic"], translate=[cx, cy, 0.0], size=[float(w), float(h)], visible=True, uvs=full_uv)
    else:
        keep = {pick["pic"], pick["holder"]}
        for p in panes:
            if p["name"] not in keep and p["name"].startswith(HIDE_PREFIXES):
                set_pane(doc, p["name"], visible=False)
        if pick["holder"]:
            set_pane(doc, pick["holder"], translate=[cx, cy, 0.0], size=[float(w), float(h)], visible=True,
                     new_name=FULL_NAME if pick["holder"] == "mask_1" else None)
            set_pane(doc, pick["pic"], translate=[0.0, 0.0, 0.0], size=[float(w), float(h)], visible=True, uvs=full_uv)
        else:
            set_pane(doc, pick["pic"], translate=[cx, cy, 0.0], size=[float(w), float(h)], visible=True, uvs=full_uv)
        if any(p["name"] == "mask_1" for p in panes) and pick["holder"] != "mask_1":
            set_pane(doc, "mask_1", new_name=FULL_NAME, visible=False)
        if any(p["name"] == "dungeon_background" for p in panes):
            set_pane(doc, "dungeon_background", translate=[cx, cy, 0.0], size=[float(max(1024, w * 2)), float(max(1024, h * 2))])
    if any(p["name"] == "Bounding_00" for p in panes):
        set_pane(doc, "Bounding_00", translate=[cx, cy, 0.0], size=[float(max(w, 320)), float(max(h, 240))])

    new_arc = build_sarc(arc.raw, {tex_name: new_tex, bflyt_name: layout_tool.build_bflyt(doc)})
    arc_path = work / arc_name
    arc_path.write_bytes(new_arc)
    stage_member(map_pack_rel(level), arc_name, arc_path, mod, work_dir=work / "staged")
    write_scale(level, scale, mod, work)
    img.save(work / "picture.png")
    state = {"scale": scale, "center": list(center), "source": source, "width": w, "height": h}
    _state_path(level).write_text(json.dumps(state), encoding="utf-8")
    return {"level": level, "shape": pick["shape"], "texture": pick["texture"], "width": w, "height": h,
            "scale": scale, "center": list(center), "picture": str(work / "picture.png"), "source": source}


def set_picture_2d(level: str, png: Path, mod: Path, source: str = "import") -> dict:
    """2D mode: replace only the picture texture (fitted to its size); pane, layout and scale stay retail."""
    import numpy as np
    from PIL import Image

    from tools import layout_tool
    from tools.export_mod import stage_member
    from tools.sarc_tool import build_sarc
    from tools.texture_tool import bflim_info, encode_bflim

    work = STATE / f"{level}_2d"
    work.mkdir(parents=True, exist_ok=True)
    arc_name, _raw, arc, _ = load_arc(level, ROOT / "build" / "__no_mod__", "2d")
    doc = layout_tool.parse_bflyt(arc.member(layout_member(arc, level)))
    pick = pick_picture(level, doc, arc)
    tex_name = f"timg/{pick['texture']}"
    orig_tex = arc.member(tex_name)
    info = bflim_info(orig_tex)
    w, h = info["width"], info["height"]
    img = _fit(Image.open(png), w, h)
    if info["format_name"] in ("ETC1", "RGB565", "RGB8"):
        bg = Image.new("RGBA", (w, h), (0, 0, 0, 255))
        bg.alpha_composite(img)
        img = bg
    new_tex = encode_bflim(np.array(img, dtype=np.uint8), info, footer_template=orig_tex)
    arc_path = work / arc_name
    arc_path.write_bytes(build_sarc(arc.raw, {tex_name: new_tex}))
    stage_member(map_pack_rel(level, "2d"), arc_name, arc_path, mod, work_dir=work / "staged")
    img.save(work / "picture.png")
    _state_path(level, "2d").write_text(json.dumps({"source": source, "width": w, "height": h}), encoding="utf-8")
    return {"level": level, "mode": "2d", "shape": pick["shape"], "texture": pick["texture"], "width": w, "height": h,
            "picture": str(work / "picture.png"), "source": source}


def _parchment(w: int, h: int):
    from PIL import Image

    try:
        from tools.sarc_tool import SarcArchive
        from tools import pack
        from tools.texture_tool import decode_bflim

        p = pack.Pack.parse((ROOT / "game_data" / "romfs" / "ui" / "map" / "d001_001a_3d.pack").read_bytes())
        arc = SarcArchive.parse(next(e for e in p.entries if e.name.endswith(".arc")).data)
        tile = Image.fromarray(decode_bflim(arc.member("timg/dungeon_background-0.bflim"))[0], "RGBA")
    except Exception:                                   # noqa: BLE001 - plain parchment colour if the tile is missing
        return Image.new("RGBA", (w, h), (214, 196, 156, 255))
    canvas = Image.new("RGBA", (w, h))
    for y in range(0, h, tile.height):
        for x in range(0, w, tile.width):
            canvas.paste(tile, (x, y))
    return canvas


# ----------------------------------------------------------------------------------------------------------------- generate
def floor_triangles(level: str) -> list[tuple[tuple[float, float, float], ...]]:
    """Up-facing triangles of the hero collision (generated file preferred, as the editor does)."""
    return collision_triangles(level)[0]


def collision_triangles(level: str):
    """(floor triangles, wall triangles) of the hero collision. Walls = steep faces: buildings, fences, cliffs."""
    from tools import collision_gen, rcb_tool

    bg = rcb_tool.bg_name(level)
    out, walls = [], []
    for s in rcb_tool.sections(collision_gen.base_rcb(bg, "chit")):
        v = s["vertices"]
        for a, b, c, _attr in s["triangles"]:
            if max(a, b, c) >= len(v):
                continue
            p, q, r = v[a], v[b], v[c]
            ux, uy, uz = q[0] - p[0], q[1] - p[1], q[2] - p[2]
            vx, vy, vz = r[0] - p[0], r[1] - p[1], r[2] - p[2]
            nx, ny, nz = uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx
            ln = math.sqrt(nx * nx + ny * ny + nz * nz)
            if ln > 1e-9 and ny / ln > 0.7:
                out.append((p, q, r))
            elif ln > 1e-9 and abs(ny / ln) < 0.35:
                walls.append((p, q, r))
    return out, walls


def level_marks(level: str) -> list[dict]:
    """Exits from the level's scene export, with the footprint of their trigger box (68-byte record: position +0x00,
    rotation +0x18, size +0x30 = x / height / z). Chests are never drawn: the map must not give them away."""
    import struct

    path = ROOT / "game_assets" / "maps" / level / "scene.json"
    try:
        objs = json.loads(path.read_text(encoding="utf-8")).get("objects", [])
    except (OSError, ValueError):
        return []
    try:
        raw = (ROOT / "game_assets" / "maps" / level / "level3d.source.bxon").read_bytes()
    except OSError:
        raw = b""
    out = []
    for o in objs:
        pos = o.get("position")
        if not pos or o.get("kind") != "exit":
            continue
        m = {"kind": "exit", "x": pos[0], "y": pos[1], "z": pos[2], "sx": 2.0, "sz": 1.0, "yaw": 0.0}
        box = (o.get("field_offsets") or {}).get("position")
        if box and raw:
            b = int(box[0], 16)
            if b + 0x3C <= len(raw):
                rot = struct.unpack_from("<3f", raw, b + 0x18)
                sx, _sy, sz = struct.unpack_from("<3f", raw, b + 0x30)
                if 0 < sx < 100 and 0 < sz < 100:
                    m.update(sx=sx, sz=sz, yaw=rot[1])
        out.append(m)
    return out


def render(level: str, w: int, h: int, marks: bool = True, max_scale: float = 4.0) -> tuple[object, float, tuple[float, float]]:
    """Top-down picture of the walkable floor: (RGBA image w x h, scale px/unit, world centre)."""
    from PIL import Image, ImageChops, ImageDraw, ImageFilter

    tris, walls = collision_triangles(level)
    if not tris:
        raise SystemExit(f"{level}: the hero collision has no floor")
    xs = [p[0] for t in tris for p in t]
    zs = [p[2] for t in tris for p in t]
    x0, x1, z0, z1 = min(xs), max(xs), min(zs), max(zs)
    pad = 24
    scale = min((w - 2 * pad) / max(x1 - x0, 1e-3), (h - 2 * pad) / max(z1 - z0, 1e-3), max_scale)
    center = ((x0 + x1) / 2, (z0 + z1) / 2)
    ss = 2                                               # draw at 2x, then downsample
    W, H = w * ss, h * ss

    def px(x, z):
        return ((w / 2 + (x - center[0]) * scale) * ss, (h / 2 + (z - center[1]) * scale) * ss)

    # height bands: quantise mean height to 0.5 units, one tone per band (higher = lighter), lower drawn first
    def mean_y(t):
        return sum(p[1] for p in t) / 3

    bands = sorted({round(mean_y(t) * 2) / 2 for t in tris})
    tone = {b: i / max(len(bands) - 1, 1) for i, b in enumerate(bands)}
    floor = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    mask = Image.new("L", (W, H), 0)
    fd, md = ImageDraw.Draw(floor), ImageDraw.Draw(mask)
    for t in sorted(tris, key=mean_y):
        k = tone[round(mean_y(t) * 2) / 2]
        col = (int(220 + 14 * k), int(168 + 16 * k), int(70 + 16 * k), 255)          # retail floor orange, higher = lighter
        poly = [px(p[0], p[2]) for p in t]
        fd.polygon(poly, fill=col, outline=col)
        md.polygon(poly, fill=255, outline=255)
    # ink border = dilated mask minus mask; shadow halo = wider dilation, offset
    grow = mask.filter(ImageFilter.MaxFilter(7))
    edge = ImageChops.subtract(grow, mask)
    halo = mask.filter(ImageFilter.MaxFilter(25)).filter(ImageFilter.GaussianBlur(8))
    out = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    shadow = Image.new("RGBA", (W, H), (204, 138, 39, 0))                       # retail rooms sit on a soft orange halo
    shadow.putalpha(halo.point(lambda v: v * 230 // 255))
    out.alpha_composite(shadow)
    out.alpha_composite(floor)
    # walls standing on the floor (houses, fences, pillars): their footprint as ink lines, only where they rise
    # from a floor (low ones within 0.3 of it), so cliffs far below / roofs far above do not scribble over the map
    wall_mask = Image.new("L", (W, H), 0)
    wd = ImageDraw.Draw(wall_mask)
    floor_y = sorted(round(mean_y(t) * 2) / 2 for t in tris)
    import bisect

    def near_floor(y):
        i = bisect.bisect_left(floor_y, y - 0.3)
        return i < len(floor_y) and floor_y[i] <= y + 2.5
    for t in walls:
        ymin = min(p[1] for p in t)
        if not near_floor(ymin):
            continue
        pts = [px(p[0], p[2]) for p in t]
        wd.line(pts + [pts[0]], fill=255, width=max(2, ss + 1))
    wall_mask = ImageChops.multiply(wall_mask, grow)          # only inside the map
    edge = ImageChops.lighter(edge, wall_mask)
    ink = Image.new("RGBA", (W, H), (150, 88, 22, 255))
    ink.putalpha(edge)
    out.alpha_composite(ink)
    if marks:
        d = ImageDraw.Draw(out)
        for m in level_marks(level):
            # retail door marks: plain green bars 8 x 3 px lying along the doorway (the trigger box's longer side),
            # turned upright for doors in side walls (3 x 10), measured on the retail Heliodor map
            x, y = px(m["x"], m["z"])
            along_x = m["sx"] >= m["sz"]
            length = max(6.0, min(14.0, 0.5 * max(m["sx"], m["sz"]) * scale)) * ss
            thick = 3.0 * ss
            hx, hy = (length / 2, thick / 2) if along_x else (thick / 2, length / 2)
            c, s_ = math.cos(m["yaw"]), math.sin(m["yaw"])
            corners = [(x + cx * c - cy * s_, y + cx * s_ + cy * c) for cx, cy in ((-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy))]
            d.polygon(corners, fill=(0, 255, 0, 255))
    return out.resize((w, h), Image.LANCZOS), scale, center


def generate(level: str, mod: Path, marks: bool = True, preview: Path | None = None, dry_run: bool = False) -> dict:
    from tools import layout_tool
    from tools.texture_tool import bflim_info

    _n, _r, arc, _m = load_arc(level, ROOT / "build" / "__no_mod__")
    doc = layout_tool.parse_bflyt(arc.member(layout_member(arc, level)))
    pick = pick_picture(level, doc, arc)
    info = bflim_info(arc.member(f"timg/{pick['texture']}"))
    # never zoom in further than the retail map of the slot (the bottom screen shows 320 x 240 of it)
    img, scale, center = render(level, info["width"], info["height"], marks=marks, max_scale=retail_scale(level) or 4.0)
    work = STATE / level
    work.mkdir(parents=True, exist_ok=True)
    if preview is None:
        # a fresh name each run: a picture viewer that still has the last one open must not block the next
        import time

        for old in work.glob("generated_*.png"):
            try:
                old.unlink()
            except OSError:
                pass
        preview = work / f"generated_{int(time.time() * 1000)}.png"
    png = preview
    img.save(png)
    if dry_run:
        return {"level": level, "png": str(png), "scale": scale, "center": list(center), "width": info["width"],
                "height": info["height"], "written": False}
    out = set_picture(level, png, mod, scale=scale, center=center, source="generated")
    out.update({"png": str(png), "written": True})
    return out


# ----------------------------------------------------------------------------------------------------------------- reset
def reset(level: str, mod: Path, mode: str = "3d") -> dict:
    p = mod / "romfs" / map_pack_rel(level, mode)
    removed = p.is_file()
    if removed:
        p.unlink()
    if mode != "3d":
        sp = _state_path(level, mode)
        if sp.is_file():
            sp.unlink()
        return {"level": level, "mode": mode, "removed": removed}
    rs = retail_scale(level)
    if rs is not None and get_scale(level, mod) != rs:
        work = STATE / level
        work.mkdir(parents=True, exist_ok=True)
        write_scale(level, rs, mod, work)
    sp = _state_path(level)
    if sp.is_file():
        sp.unlink()
    return {"level": level, "removed": removed, "scale": rs}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("cmd", choices=["get", "set", "generate", "reset"])
    ap.add_argument("level")
    ap.add_argument("--mod", type=Path, default=ROOT / "mod")
    ap.add_argument("--png", type=Path)
    ap.add_argument("--scale", type=float)
    ap.add_argument("--center", type=float, nargs=2)
    ap.add_argument("--no-marks", action="store_true")
    ap.add_argument("--preview", type=Path)
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--mode", choices=["3d", "2d"], default="3d", help="which bottom-screen map: 3D mode or 2D mode")
    a = ap.parse_args()
    if a.mode == "2d" and a.cmd == "generate":
        raise SystemExit("generate is 3D only (the 2D map transform is not decoded); use set --mode 2d --png")
    if a.cmd == "get":
        out = get(a.level, a.mod, a.png, a.mode)
    elif a.cmd == "set":
        if a.png is None:
            raise SystemExit("set needs --png")
        out = set_picture(a.level, a.png, a.mod, a.scale, tuple(a.center) if a.center else None, mode=a.mode)
    elif a.cmd == "generate":
        out = generate(a.level, a.mod, marks=not a.no_marks, preview=a.preview, dry_run=a.dry_run)
    else:
        out = reset(a.level, a.mod, a.mode)
    print(json.dumps(out, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
