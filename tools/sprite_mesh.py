#!/usr/bin/env python3
"""Turn a pixel sprite (PNG with transparency) into a solid 3D mesh, the way 2D item sprites are usually extruded:
front and back quads for every opaque pixel, plus a side quad on every pixel edge that borders a transparent pixel
(1 px thick). Used by ``tools/weapon_model.py`` to build a weapon model from a picture.

The sprite is drawn pommel bottom-left to tip top-right; ``weapon_spec`` lays that diagonal along the weapon's +Z axis.
"""
from __future__ import annotations

import math
from pathlib import Path


def sprite_quads(png: Path):
    """[(corners in sprite space (x right, y up, z = thickness -0.5..0.5 px), uvs (u, v from the top), normal)]"""
    from PIL import Image

    img = Image.open(png).convert("RGBA")
    w, h = img.size
    px = img.load()
    solid = lambda x, y: 0 <= x < w and 0 <= y < h and px[x, y][3] > 0  # noqa: E731
    quads = []
    for y in range(h):
        for x in range(w):
            if not solid(x, y):
                continue
            x0, x1 = x, x + 1
            y0, y1 = h - 1 - y, h - y
            u0, u1, v0, v1 = x / w, (x + 1) / w, y / h, (y + 1) / h
            uc = ((u0 + u1) / 2, (v0 + v1) / 2)
            quads.append(([(x0, y1, .5), (x0, y0, .5), (x1, y0, .5), (x1, y1, .5)], [(u0, v0), (u0, v1), (u1, v1), (u1, v0)], (0, 0, 1)))
            quads.append(([(x1, y1, -.5), (x1, y0, -.5), (x0, y0, -.5), (x0, y1, -.5)], [(u1, v0), (u1, v1), (u0, v1), (u0, v0)], (0, 0, -1)))
            if not solid(x, y - 1):    # top edge
                quads.append(([(x0, y1, -.5), (x0, y1, .5), (x1, y1, .5), (x1, y1, -.5)], [uc] * 4, (0, 1, 0)))
            if not solid(x, y + 1):    # bottom edge
                quads.append(([(x0, y0, .5), (x0, y0, -.5), (x1, y0, -.5), (x1, y0, .5)], [uc] * 4, (0, -1, 0)))
            if not solid(x - 1, y):
                quads.append(([(x0, y1, -.5), (x0, y0, -.5), (x0, y0, .5), (x0, y1, .5)], [uc] * 4, (-1, 0, 0)))
            if not solid(x + 1, y):
                quads.append(([(x1, y1, .5), (x1, y0, .5), (x1, y0, -.5), (x1, y1, -.5)], [uc] * 4, (1, 0, 0)))
    return quads


def to_weapon(p, grip=(3.0, 3.0), px=0.06):
    """Sprite space -> weapon model space: the diagonal (pommel -> tip) becomes +Z, the sprite plane is XZ, thickness on Y.
    ``grip`` is the pixel the hand holds, ``px`` game units per sprite pixel (0.06: a 16 px sword is as long as retail ones)."""
    sx, sy, sz = p[0] - grip[0], p[1] - grip[1], p[2]
    r = 1 / math.sqrt(2)
    return ((sx - sy) * r * px, sz * px, (sx + sy) * r * px)


def weapon_normal(n):
    r = 1 / math.sqrt(2)
    return ((n[0] - n[1]) * r, n[2], (n[0] + n[1]) * r)


def weapon_spec(donor: Path, png: Path, tex_name: str, material: str, grip=(3.0, 3.0), px=0.06) -> dict:
    """A tools/bch_build ``build`` spec: the donor weapon model with its mesh replaced by the extruded sprite."""
    verts, tris = [], []
    for corners, uvs, n in sprite_quads(png):
        base = len(verts)
        nn = weapon_normal(n)
        for c, uv in zip(corners, uvs):
            x, y, z = to_weapon(c, grip, px)
            verts.append([round(x, 5), round(y, 5), round(z, 5), uv[0], 1 - uv[1], *nn, 0.28, 0.28, 0.28, 1.0])
        tris += [base, base + 1, base + 2, base, base + 2, base + 3]
    return {"donor": str(donor), "textures": [{"name": tex_name, "png": str(png), "format": "RGBA8"}],
            "materials": [{"name": material, "template": None, "tex0": tex_name, "nearest": True, "alpha_test": 128}],
            "meshes": [{"material": material, "template_mesh": 0, "verts": verts, "tris": tris}]}
