#!/usr/bin/env python3
"""RP3f part 3 parity: the model tools in Python (`python -m tools.X`, BchBuild.exe) and Rust (`dqxi tool tools.X`).

Uses the sandbox of tools/parity_level_tools.py (game_data linked read only, tools/ copied so Python's ROOT is the
sandbox, an empty mod/) under build/rp/model_tools/sandbox. After every command the printed text, the exit code and
every file under the sandbox are compared (PNGs by pixels).

    python tools/parity_model_tools.py                 # every case (about a minute)
    python tools/parity_model_tools.py --only item_icon
Developer tool; nothing is written outside build/rp/model_tools.
"""
from __future__ import annotations

import argparse
import json
import os
import random
import shutil
import struct
import sys
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from tools import parity_level_tools as plt  # noqa: E402

RP = ROOT / "build" / "rp" / "model_tools"
plt.RP = RP
plt.SANDBOX = RP / "sandbox"
plt.INPUTS = RP / "inputs"
INPUTS = plt.INPUTS


def png(path: Path, w: int, h: int, mode: str, seed: int, sprite: bool = False) -> Path:
    """a small PNG writer: mode rgba | rgb | pal; sprite: a transparent diagonal blade on a transparent ground"""
    rnd = random.Random(seed)
    ct, ch = {"rgba": (6, 4), "rgb": (2, 3), "pal": (3, 1)}[mode]
    rows = bytearray()
    for y in range(h):
        rows.append(0)
        for x in range(w):
            if sprite:
                on = abs((w - 1 - y) - x) <= 1 or (x < 4 and y > h - 5)
                rows += bytes([60 + x * 9 & 255, 90 + y * 7 & 255, 200, 255 if on else 0])
                continue
            for c in range(ch):
                v = (x * 37 + y * 11 + c * 53 + rnd.randrange(16)) & 0xFF
                rows.append(v & 15 if mode == "pal" else v)

    def chunk(t: bytes, d: bytes) -> bytes:
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, ct, 0, 0, 0))
    if mode == "pal":
        data += chunk(b"PLTE", bytes(rnd.randrange(256) for _ in range(48)))
        data += chunk(b"tRNS", bytes(rnd.randrange(256) for _ in range(16)))
    data += chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b"")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return path


def inputs() -> dict[str, Path]:
    INPUTS.mkdir(parents=True, exist_ok=True)
    out = {
        "icon16": png(INPUTS / "icon16.png", 16, 16, "rgba", 1),
        "icon200": png(INPUTS / "icon200.png", 200, 150, "rgb", 2),
        "iconpal": png(INPUTS / "iconpal.png", 40, 24, "pal", 3),
        "sword": png(INPUTS / "sword.png", 16, 16, "rgba", 4, sprite=True),
        "sword24": png(INPUTS / "sword24.png", 24, 20, "rgba", 5, sprite=True),
        "wall": png(INPUTS / "tex" / "wall.png", 100, 60, "rgba", 6),
        "tile": png(INPUTS / "tex" / "tile.png", 32, 32, "rgb", 7),
        "big": png(INPUTS / "tex" / "big.png", 700, 90, "rgb", 8),
    }
    (INPUTS / "room.mtl").write_text(
        "newmtl wall\nmap_Kd tex/wall.png\nnewmtl floor\nKd 0.2 0.6 1.5\nnewmtl glass\nmap_Kd -s 1 1 tex/tile.png\nd 0.5\n"
        "newmtl sky\nmap_Kd tex/big.png\nnewmtl missing\nmap_Kd tex/nope.png\nTr 0.25\n", encoding="utf-8")
    (INPUTS / "room.obj").write_text(
        "mtllib room.mtl\n"
        "v -5 0 -5 0.2 0.3 0.4\nv 5 0 -5 1 1 1\nv 5 0 5 0 0 0\nv -5 0 5 0.5 0.25 0.125\n"
        "vt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nvn 0 1 0\n"
        "usemtl floor\nf 1/1/1 4/4/1 3/3/1 2/2/1\n"
        "v -5 3 -5\nv 5 3 -5\nv 5 3 5\nv -5 3 5\n"
        "usemtl wall\nf 1/1 2/2 6/3 5/4\nf 2 3 7 6\nf 3/1 4/2 8/3 7/4\nf 1//1 5//1 8//1 4//1\n"
        "usemtl glass\nv -1 0.25 -1\nv 1 0.25 -1\nv 1 0.25 1\nv -1 0.25 1\nf -4 -1 -2 -3\n"
        "usemtl sky\nv -5 9 -5\nv 5 9 -5\nv 5 9 5\nf -3 -1 -2\n"
        "usemtl missing\nv 0.3333333 0 0.1234567\nv 2.00005 0 0.00005\nv 0.99995 1.00005 -0.00004\nf -3/-1 -2/-2 -1/-3\n"
        "usemtl unknown\nf 1 2 3\n", encoding="utf-8")
    (INPUTS / "tiny.obj").write_text("v 0 0 0\nv 0.1 0 0\nv 0 0 0.1\nf 1 2 3\n", encoding="utf-8")
    (INPUTS / "empty.obj").write_text("v 0 0 0\n", encoding="utf-8")
    # many triangles: one material split across meshes (60,000 corners each)
    lines = []
    n = 0
    for i in range(110):
        for j in range(110):
            lines.append(f"v {i * 0.1:.3f} {(i * j) % 7 * 0.01:.3f} {j * 0.1:.3f}")
    for i in range(109):
        for j in range(109):
            a = i * 110 + j + 1
            lines.append(f"f {a} {a + 1} {a + 111} {a + 110}")
            n += 2
    (INPUTS / "grid.obj").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return out


def synth_gltf(path: Path, seed: int) -> Path:
    """an unskinned glTF that reaches what the game GLBs do not: mesh nodes (one with a matrix, one nameless),
    strip / fan / list / point primitives, normalized u8 colours, no normals (computed), a sparse accessor, data-URI
    buffer and PNGs (non-power-of-two: BILINEAR and NEAREST fits), MASK / doubleSided materials, a factor-only
    material, STEP / CUBICSPLINE / LINEAR channels and an unsupported path"""
    import base64
    rnd = random.Random(seed)
    blob = bytearray()

    def add(data: bytes) -> int:
        while len(blob) % 4:
            blob.append(0)
        off = len(blob)
        blob.extend(data)
        return off

    views, accs = [], []

    def acc(data: bytes, ctype: int, typ: str, count: int, **kw) -> int:
        views.append({"buffer": 0, "byteOffset": add(data), "byteLength": len(data)})
        accs.append({"bufferView": len(views) - 1, "componentType": ctype, "type": typ, "count": count, **kw})
        return len(accs) - 1

    def f32(vals) -> bytes:
        return struct.pack(f"<{len(vals)}f", *vals)

    n = 6
    p_acc = acc(f32([rnd.uniform(-1, 1) for _ in range(n * 3)]), 5126, "VEC3", n)
    uv_acc = acc(f32([rnd.random() for _ in range(n * 2)]), 5126, "VEC2", n)
    col_acc = acc(bytes(rnd.randrange(256) for _ in range(n * 4)), 5121, "VEC4", n, normalized=True)
    strip = acc(struct.pack("<6H", 0, 1, 2, 3, 4, 5), 5123, "SCALAR", 6)
    fan = acc(bytes([0, 2, 3, 4, 5, 1, 0, 0]), 5121, "SCALAR", 6)
    views.append({"buffer": 0, "byteOffset": add(struct.pack("<2H", 1, 4)), "byteLength": 4})
    views.append({"buffer": 0, "byteOffset": add(f32([0.5, 0.25, -0.75, 0.1, 0.2, 0.3])), "byteLength": 24})
    accs.append({"bufferView": accs[p_acc]["bufferView"], "componentType": 5126, "type": "VEC3", "count": n,
                 "sparse": {"count": 2, "indices": {"bufferView": len(views) - 2, "componentType": 5123},
                            "values": {"bufferView": len(views) - 1}}})
    sparse_pos = len(accs) - 1
    t_acc = acc(f32([0.0, 0.5, 1.0, 1.7]), 5126, "SCALAR", 4)
    tr_acc = acc(f32([rnd.uniform(-1, 1) for _ in range(12)]), 5126, "VEC3", 4)
    cs_acc = acc(f32([rnd.uniform(-1, 1) for _ in range(48)]), 5126, "VEC4", 12)
    st_acc = acc(f32([rnd.uniform(0.5, 1.5) for _ in range(12)]), 5126, "VEC3", 4)

    def png_b64(w: int, h: int, s: int) -> str:
        tmp = INPUTS / f"_t{s}.png"
        png(tmp, w, h, "rgba", s)
        return "data:image/png;base64," + base64.b64encode(tmp.read_bytes()).decode()

    g = {
        "asset": {"version": "2.0"},
        "scenes": [{"nodes": [0, 2]}],
        "nodes": [
            {"name": "Body Part!", "mesh": 0, "children": [1], "translation": [0.1, 0.2, 0.3], "rotation": [0, 0.3826834, 0, 0.9238795], "scale": [1.5, 1.5, 1.5]},
            {"name": "arm.L", "mesh": 1, "matrix": [1, 0, 0, 0, 0, 0.8, 0.6, 0, 0, -0.6, 0.8, 0, 0.5, 1, -0.25, 1]},
            {"name": "", "children": [3], "translation": [1, 2, 3]},
            {"mesh": 2},
        ],
        "meshes": [
            {"name": "body", "primitives": [
                {"attributes": {"POSITION": p_acc, "TEXCOORD_0": uv_acc, "COLOR_0": col_acc}, "indices": strip, "mode": 5, "material": 0},
                {"attributes": {"POSITION": sparse_pos}, "indices": fan, "mode": 6, "material": 1},
                {"attributes": {"POSITION": p_acc}, "mode": 0},
            ]},
            {"primitives": [{"attributes": {"POSITION": p_acc, "TEXCOORD_0": uv_acc}, "material": 2}]},
            {"primitives": [{"attributes": {"POSITION": p_acc}, "material": 7}]},
        ],
        "materials": [
            {"name": "skin mat", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}, "alphaMode": "MASK", "alphaCutoff": 0.3, "doubleSided": True},
            {"pbrMetallicRoughness": {"baseColorFactor": [0.25, 0.5, 0.996, 0.5]}},
            {"name": "__", "pbrMetallicRoughness": {"baseColorTexture": {"index": 1}}, "alphaMode": "MASK"},
        ],
        "textures": [{"source": 0}, {"source": 1}],
        "images": [{"uri": png_b64(100, 40, seed)}, {"uri": png_b64(20, 12, seed + 1)}],
        "animations": [
            {"name": "wave", "samplers": [{"input": t_acc, "output": tr_acc, "interpolation": "STEP"},
                                          {"input": t_acc, "output": cs_acc, "interpolation": "CUBICSPLINE"},
                                          {"input": t_acc, "output": st_acc}],
             "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}},
                          {"sampler": 1, "target": {"node": 1, "path": "rotation"}},
                          {"sampler": 2, "target": {"node": 1, "path": "scale"}},
                          {"sampler": 2, "target": {"node": 0, "path": "weights"}}]},
            {"samplers": [{"input": t_acc, "output": tr_acc}], "channels": [{"sampler": 0, "target": {"node": 3, "path": "translation"}}]},
        ],
        "accessors": accs,
        "bufferViews": views,
        "buffers": [{"byteLength": len(blob), "uri": "data:application/octet-stream;base64," + base64.b64encode(bytes(blob)).decode()}],
    }
    path.write_text(json.dumps(g), encoding="utf-8")
    return path


def edit_inputs(bch_rel: str, tag: str, seed: int) -> tuple[Path, Path, Path]:
    """OBJs for model_patch: moved positions (unique draws in parse order), reversed triangle winding, one vertex short"""
    from tools.model_tool import BchParser

    raw = (ROOT / bch_rel).read_bytes()
    meshes = [m for mo in BchParser(raw, source_path=ROOT / bch_rel).parse_models("patched", dedupe=False) for m in mo.meshes
              if m.positions and m.indices]
    order, seen = [], set()
    for m in meshes:
        k = (tuple(round(c, 4) for q in m.positions for c in q), tuple(m.indices))
        if k not in seen:
            seen.add(k)
            order.append(m)
    rnd = random.Random(seed)
    pos, ind = [], []
    base = 0
    for gi, m in enumerate(order):
        pos.append(f"o g{gi}")
        ind.append(f"g g{gi}")
        for x, y, z in m.positions:
            ind.append(f"v {x!r} {y!r} {z!r}")
            if rnd.random() < 0.3:
                x, z = x + rnd.uniform(-0.5, 0.5), z + rnd.uniform(-0.25, 0.25)
            pos.append(f"v {x!r} {y!r} {z!r}")
        idx = m.indices
        for k in range(0, len(idx) - 2, 3):
            a, b, c = idx[k:k + 3]
            ind.append(f"f {base + a + 1} {base + c + 1} {base + b + 1}")
        base += len(m.positions)
    out = (INPUTS / f"{tag}_pos.obj", INPUTS / f"{tag}_ind.obj", INPUTS / f"{tag}_short.obj")
    out[0].write_text("\n".join(pos) + "\n", encoding="utf-8")
    out[1].write_text("\n".join(ind) + "\n", encoding="utf-8")
    out[2].write_text("\n".join(pos[:-1]) + "\n", encoding="utf-8")
    return out


def import_objs() -> dict[str, Path]:
    """OBJs for model_import: a cube with uv / normals / quads / negative indices; a scene with draw groups"""
    cube = ["# cube", "mtllib none.mtl"]
    for x in (-0.6, 0.6):
        for y in (0.0, 1.3):
            for z in (-0.4, 0.4):
                cube.append(f"v {x} {y} {z}")
    cube += ["vt 0 0", "vt 1 0", "vt 1 1", "vt 0 1", "vt 0.5 0.25", "vn 0 0 1", "vn 0 1 0", "vn -0.7071 0 0.7071"]
    cube += ["f 1/1/1 2/2/1 4/3/1 3/4/1", "f 5/1/2 7/2/2 8/3/2 6/4/2", "f 1//3 5//3 6//3", "f -1/-1 -2/-2 -3/-3",
             "f 2 6 8 4", "f 3/5 4/5 8/5 7/5", "l 1 2", "f 1 2"]
    scene = ["o draw0", "v 0 0 0", "v 1 0 0", "v 0 1 0", "vt 0 0", "f 1/1 2/1 3/1",
             "o 1_body", "v 0 0 1", "v 1 0 1", "v 0 1 1", "v 1 1 1", "vn 0 0 1", "f 4//1 5//1 7//1 6//1",
             "g junk", "f 1 2 3", "o draw0", "f 3 2 1"]
    out = {"cube": INPUTS / "cube.obj", "scene": INPUTS / "scene.obj", "empty": INPUTS / "noface.obj", "huge": INPUTS / "far.obj"}
    out["cube"].write_text("\n".join(cube) + "\n", encoding="utf-8")
    out["scene"].write_text("\r\n".join(scene) + "\r\n", encoding="utf-8")
    out["empty"].write_text("v 0 0 0\nv 1 0 0\n", encoding="utf-8")
    out["huge"].write_text("v 1e300 0 0\nv 0 1 0\nv 0 0 1\nf 1 2 3\n", encoding="utf-8")
    return out


def icons(k: int) -> list[str]:
    files = sorted((ROOT / "game_data" / "romfs" / "ui" / "item").glob("*.bch"))
    return [f.stem for f in files[:: max(1, len(files) // k)][:k]]


def cases(only: str | None) -> list[tuple[str, list[str]]]:
    i = inputs()
    mod = str(plt.SANDBOX / "mod")
    c: list[tuple[str, list[str]]] = []
    if only in (None, "item_icon"):
        ic = icons(4)
        c += [
            ("item_icon", ["import", str(i["icon16"]), ic[0]]),
            ("item_icon", ["import", str(i["icon200"]), ic[1], "--mod", mod]),
            ("item_icon", ["import", str(i["iconpal"]), ic[2], "--smooth"]),
            ("item_icon", ["import", str(i["icon200"]), ic[3], "--pixel"]),
            ("item_icon", ["import", str(i["icon16"]), ic[0], "--smooth"]),
            ("item_icon", ["reset", ic[0]]),
            ("item_icon", ["reset", ic[1], "--mod", mod]),
            ("item_icon", ["import", str(i["icon16"]), "NoSuchIcon_0000"]),
            ("item_icon", ["import", str(i["icon16"]), ic[0], "--smooth", "--pixel"]),
            ("item_icon", ["bogus"]),
        ]
    if only in (None, "weapon_model"):
        from tools import weapon_model
        fr = weapon_model.free(ROOT / "game_data" / "packs" / "syscmn" / "item.bxon")
        f2, b2 = fr["field"][len(fr["field"]) // 2], fr["battle"][-1]
        c += [
            ("weapon_model", ["sprite", str(i["sword24"]), "--field", f"{f2['row']}:{f2['variant']}", "--battle", f"{b2['row']}:{b2['variant']}", "--grip", "2.5,4", "--px", "0.045"]),
            ("weapon_model", ["free"]),
            ("weapon_model", ["sprite", str(i["sword"]), "--field", "1098:0", "--battle", "1267:0"]),
            ("weapon_model", ["sprite", str(i["sword24"]), "--field", "1098:1", "--battle", "1267:2", "--grip", "2.5,4", "--px", "0.045", "--mod", mod]),
            ("weapon_model", ["free"]),
            ("weapon_model", ["sprite", str(i["sword"]), "--field", "1098:0"]),
            ("weapon_model", ["sprite", str(i["sword"]), "--field", "0:0", "--battle", "1267:0"]),
        ]
    if only in (None, "level_model"):
        out = str(RP / "sandbox" / "build" / "level_model" / "room" / "room")
        c += [
            ("level_model", [str(INPUTS / "room.obj"), out]),
            ("level_model", [str(INPUTS / "room.obj"), out + "2", "--scale", "1.7", "--ceiling", "2.5"]),
            ("level_model", [str(INPUTS / "tiny.obj"), str(RP / "sandbox" / "build" / "level_model" / "tiny" / "tiny")]),
            ("level_model", [str(INPUTS / "grid.obj"), str(RP / "sandbox" / "build" / "level_model" / "grid" / "grid")]),
            ("level_model", [str(INPUTS / "empty.obj"), out + "3"]),
            ("level_model", [str(INPUTS / "room.obj"), out, "--scale", "1.5", "--install-level", "b002_105a", "--mod", mod]),
            ("level_model", [str(INPUTS / "room.obj"), out, "--install-level", "d020_003a", "--mod", mod, "--collision"]),
            ("level_model", ["--reset-level", "b002_105a", "--mod", mod]),
            ("level_model", [str(INPUTS / "room.obj")]),
        ]
    if only in (None, "monster_import"):
        glbs = sorted((ROOT / "game_assets" / "blender").glob("*.glb"))
        syn = synth_gltf(INPUTS / "synth.gltf", 9)
        for g in glbs + [syn]:
            c.append(("monster_import", ["inspect-source", str(g)]))
        c += [
            ("monster_import", ["inspect-family", "m001"]),
            ("monster_import", ["inspect-family", "m043", "--variant", "a"]),
            ("monster_import", ["inspect-family", "m002", "--variant", "c", "--btl-from", "m001"]),
            ("monster_import", ["inspect-family", "m999"]),
            ("monster_import", ["inspect-source", str(INPUTS / "missing.glb")]),
        ]
        from tools import monster_import as mi
        fam = mi.inspect_family("m001", "a")
        src = mi.inspect_source(ROOT / "game_assets" / "blender" / "m043a_h.glb")
        sb = [b["name"] for b in src["bones"]]
        sc = [x["name"] for x in src["clips"]]
        fc = fam["field_carriers"]
        spec1 = {"source": str(ROOT / "game_assets" / "blender" / "m043a_h.glb"), "family": "m001", "variant": "a", "scale": 0.8,
                 "bone_map": {sb[2]: fc[0], sb[3]: fc[1], sb[7]: fc[3], sb[8]: ""},
                 "attach_bones": {"head": sb[4], "root": sb[1], "hit": "nope"},
                 "battle_clip_map": {fam["battle_clips"][0]["name"]: sc[0], fam["battle_clips"][3]["name"]: sc[3], "no_such": sc[0]},
                 "field_clip_map": {fam["field_clips"][0]["name"]: sc[3]},
                 "mod_dir": "mod"}
        spec2 = {"source": str(syn), "family": "m002", "variant": "c", "btl_from": "m001", "add_field_bxon": False,
                 "field_clip_map": {"x": "wave"}, "battle_clip_map": {fam["battle_clips"][1]["name"]: "wave"},
                 "mod_dir": str(plt.SANDBOX / "mod"), "work_dir": "build/mi_synth"}
        spec3 = {"source": str(syn), "family": "m999", "mod_dir": "mod"}
        for k, s in enumerate([spec1, spec2, spec3]):
            f = INPUTS / f"mi_spec{k}.json"
            f.write_text(json.dumps(s), encoding="utf-8")
            c.append(("monster_import", ["import", "--spec", str(f)]))
    if only in (None, "character_import"):
        syn = synth_gltf(INPUTS / "synth2.gltf", 21)
        c += [
            ("character_import", ["list-free"]),
            ("character_import", ["inspect-donor", "cha04401c"]),
            ("character_import", ["inspect-donor", "cha01000b"]),
            ("character_import", ["inspect-donor", "zzz"]),
        ]
        from tools import character_import as ci
        from tools import monster_import as mi
        donor = ci.inspect_donor("cha04401c")
        src = mi.inspect_source(ROOT / "game_assets" / "blender" / "cha01000a_h.glb")
        sb = [b["name"] for b in src["bones"]]
        spec1 = {"source": str(ROOT / "game_assets" / "blender" / "cha01000a_h.glb"), "donor": "cha04401c", "scale": 1.0,
                 "bone_map": {b: b for b in sb if b in donor["bones"]}, "region": 21, "npc_row": 0, "mod_dir": "mod"}
        spec2 = {"source": str(syn), "donor": "cha01000c", "top_scale": 1.1, "scale": 0.5, "region": 21, "npc_row": 9999, "mod_dir": "mod"}
        spec3 = {"source": str(syn), "donor": "cha01000b", "update_npc_list": False, "mod_dir": "mod"}
        for k, s in enumerate([spec1, spec2, spec3]):
            f = INPUTS / f"ci_spec{k}.json"
            f.write_text(json.dumps(s), encoding="utf-8")
            c.append(("character_import", ["import", "--spec", str(f)]))
    if only in (None, "bch_edit", "model_import", "model_patch", "bch_texture_patch", "asset_replace"):
        objs = import_objs()
        small = "game_data/packs/3d/model/g3004c/g3004c.bch"         # two bone-placed draws
        cha = "game_data/packs/3d/model/cha02101a_l/cha02101a_l.bch"  # skinned + bone-placed draws
        lvl = "game_data/packs/3d/bg/b002_105a/b002_105a.bch"
        out = "mi"
        if only in (None, "bch_edit", "model_import"):
            c += [
                ("model_import", [small, str(objs["cube"]), "--draw", "0", "--out", f"{out}_a.bch"]),
                ("model_import", [small, str(objs["cube"]), "--draw", "-1", "--out", f"{out}_b.bch"]),
                ("model_import", [cha, str(objs["cube"]), "--draw", "2", "--out", f"{out}_c.bch"]),
                ("model_import", [cha, str(objs["scene"]), "--out", f"{out}_d.bch"]),
                ("model_import", [lvl, str(objs["cube"]), "--draw", "3", "--out", f"{out}_e.bch"]),
                ("model_import", [lvl, str(objs["scene"]), "--out", f"{out}_f.bch"]),
                ("model_import", [small, str(objs["cube"]), "--draw", "99", "--out", f"{out}_g.bch"]),
                ("model_import", [small, str(objs["empty"]), "--draw", "0", "--out", f"{out}_h.bch"]),
                ("model_import", [small, str(objs["huge"]), "--draw", "0", "--out", f"{out}_i.bch"]),
                ("model_import", [small, str(objs["cube"]), "--out", f"{out}_j.bch"]),
                ("model_import", [small, str(objs["cube"])]),
                ("model_import", [small, str(INPUTS / "missing.obj"), "--draw", "0", "--out", f"{out}_k.bch"]),
            ]
        sp = edit_inputs(small, "small", 3)
        cp = edit_inputs(cha, "cha", 4)
        lp = edit_inputs(lvl, "lvl", 5)
        if only in (None, "bch_edit", "model_patch"):
            c += [
                ("model_patch", [small, str(sp[0]), "--out", f"{out}_p1.bch"]),
                ("model_patch", [cha, str(cp[0]), "--out", f"{out}_p2.bch"]),
                ("model_patch", [lvl, str(lp[0]), "--out", f"{out}_p3.bch"]),
                ("model_patch", [cha, str(cp[1]), "--indices", "--out", f"{out}_p4.bch"]),
                ("model_patch", [lvl, str(lp[1]), "--indices", "--out", f"{out}_p5.bch"]),
                ("model_patch", [cha, str(cp[2]), "--out", f"{out}_p6.bch"]),
                ("model_patch", [cha, str(sp[1]), "--indices", "--out", f"{out}_p7.bch"]),
                ("model_patch", [cha, "--dump-json", f"{out}_dump.json"]),
                ("model_patch", [cha, str(cp[0])]),
            ]
        tex = {
            "etc1": ("game_data/packs/2d/battle2/bg/bg/bg.bch", "00", 512, 128),
            "etc1a4": ("game_data/packs/2d/battle2/enemy/enemy/enemy_l.bch", "00", 128, 128),
            "rgba5551": ("game_data/packs/2d/battle2/enemy_anim/m001a/m001a/m001a.bch", "m001a_1", 128, 64),
            "rgb565": ("game_data/packs/2d/bg/b001_101a/b001_101a.bch", "b001_101a_rgb_daytime", 128, 128),
            "rgba4": ("game_data/packs/2d/model/g0010a/g0010a.bch", "g0010a", 16, 32),
            "la8": ("game_data/packs/2dcmn/common2d_tex.bch", "effect_mist", 128, 128),
            "rgba8": ("game_data/packs/2dcmn/common2d_tex.bch", "gradation", 8, 32),
            "l8": ("game_data/packs/2d/battle2/common/common/pattern_00.bch", "pattern_00", 32, 32),
            "l4": ("game_data/packs/3d/bg/b018_001a_cs/b018_001a_cs.bch", "mt_b018_white01", 8, 8),
        }
        if only in (None, "bch_edit", "bch_texture_patch"):
            for k, (b, name, w, h) in tex.items():
                img = png(INPUTS / f"tp_{k}.png", w, h, ["rgba", "rgb", "pal"][len(k) % 3], len(k) * 7)
                c.append(("bch_texture_patch", ["--bch", b, "--texture", name.upper() if k == "l8" else name, "--png", str(img), "--out", f"{out}_t_{k}.bch"]))
            odd = png(INPUTS / "tp_odd.png", 100, 40, "rgba", 77)
            c += [
                ("bch_texture_patch", ["--bch", tex["etc1a4"][0], "--list"]),
                ("bch_texture_patch", ["--bch", tex["la8"][0], "--list"]),
                ("bch_texture_patch", ["--bch", tex["etc1a4"][0], "--texture", "00", "--png", str(odd), "--resize", "--out", f"{out}_t_rs.bch"]),
                ("bch_texture_patch", ["--bch", str(shutil.copy2(ROOT / tex["rgba4"][0], INPUTS / "g0010a.bch")), "--texture", "g0010a", "--png", str(odd), "--resize"]),
                ("bch_texture_patch", ["--bch", tex["etc1a4"][0], "--texture", "00", "--png", str(odd)]),
                ("bch_texture_patch", ["--bch", tex["etc1a4"][0], "--texture", "nope", "--png", str(odd)]),
                ("bch_texture_patch", ["--list"]),
                ("bch_texture_patch", ["--bch", tex["etc1a4"][0]]),
            ]
        if only in (None, "bch_edit", "asset_replace"):
            a_small, a_cha = small.removeprefix("game_data/packs/"), cha.removeprefix("game_data/packs/")
            a_tex = tex["rgb565"][0].removeprefix("game_data/packs/")
            timg = INPUTS / "tp_rgb565.png"
            odd = INPUTS / "tp_odd.png"
            ar = "asset_replace"
            c += [
                (ar, ["inspect", "--family", "model", "--asset", a_cha, "--json"]),
                (ar, ["inspect", "--family", "model-texture", "--asset", a_tex, "--texture", "B001_101A_RGB_DAYTIME"]),
                (ar, ["inspect", "--family", "model-texture", "--asset", a_tex, "--texture", "nope", "--json"]),
                (ar, ["inspect", "--family", "model", "--asset", "3d/model/g3004c/g3004c.obj", "--json"]),
                (ar, ["inspect", "--family", "model", "--asset", "3d/model/zz/zz.bch", "--json"]),
                (ar, ["export", "--family", "model", "--asset", a_small, "--json"]),
                (ar, ["export", "--family", "model-texture", "--asset", a_cha, "--out", "build/ex2"]),
                (ar, ["replace", "--family", "model", "--asset", a_cha, "--file", str(cp[0]), "--stage", "--preview", "--json"]),
                (ar, ["replace", "--family", "model", "--asset", a_small, "--file", str(sp[1]), "--indices", "--preview", "--json"]),
                (ar, ["replace", "--family", "model", "--asset", a_cha, "--file", str(cp[2]), "--json"]),
                (ar, ["replace", "--family", "model", "--asset", a_cha, "--file", str(objs["empty"]), "--indices", "--json"]),
                (ar, ["replace", "--family", "model", "--asset", a_cha, "--file", str(objs["huge"]), "--json"]),
                (ar, ["replace", "--family", "model-texture", "--asset", a_tex, "--texture", "b001_101a_rgb_daytime", "--file", str(timg), "--stage", "--preview", "--json"]),
                (ar, ["replace", "--family", "model-texture", "--asset", a_tex, "--texture", "b001_101a_rgb_daytime", "--file", str(odd), "--json"]),
                (ar, ["replace", "--family", "model-texture", "--asset", a_tex, "--texture", "b001_101a_rgb_daytime", "--file", str(odd), "--allow-resize", "--json"]),
                (ar, ["replace", "--family", "model-texture", "--asset", a_tex, "--file", str(timg), "--json"]),
                (ar, ["replace", "--family", "model-texture", "--asset", a_tex, "--texture", "x", "--file", str(INPUTS / "missing.png"), "--json"]),
            ]
    if only in (None, "custom_room"):
        cr = "custom_room"
        c += [
            (cr, ["build", "--mod", "mod"]),
            (cr, ["ENV:CR_DONOR=church", "ENV:CR_PLAIN=coll", "ENV:CR_SKIP=monster", "build", "--mod", "mod_c", "--item", "5", "--line", "テスト　です"]),
            (cr, ["ENV:CR_PLAIN=1", "build", "--mod", "mod_p"]),
            (cr, ["ENV:CR_SKIP=dup,text,chest,lm", "ENV:CR_PLAIN=model", "build", "--mod", "mod_s"]),
            (cr, ["ENV:CR_DUPID=12", "ENV:CR_DONOR=church", "build", "--mod", "mod_d"]),
            (cr, ["build", "--item", "x"]),
            (cr, ["make"]),
        ]
    return c


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")   # diffs print Japanese names; cp1252 consoles crashed
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--only")
    ap.add_argument("--verbose", action="store_true")
    a = ap.parse_args()
    todo = cases(a.only)
    levels = ["b002_105a", "d020_003a", "b002_101a"]
    results = {}
    if "game_assets/models" not in plt.LINKS:
        plt.LINKS = plt.LINKS + ("game_assets/models",)          # the skin / material manifests the BCH parser reads
    for side in ("py", "rs"):
        plt.make_sandbox(levels)
        # as text_tool: resolve() would follow the game_data junction out of the sandbox and lose the manifest key
        mt = plt.SANDBOX / "tools" / "model_tool.py"
        src = mt.read_text(encoding="utf-8")
        assert "self.source_path = Path(source_path).resolve() if source_path else None" in src
        mt.write_text(src.replace("self.source_path = Path(source_path).resolve() if source_path else None",
                                  "self.source_path = Path(source_path).absolute() if source_path else None"), encoding="utf-8")
        prev = plt.SANDBOX / "game_assets" / "textures" / "ui" / "item"
        prev.mkdir(parents=True, exist_ok=True)
        for ic in icons(4)[:2]:
            src = ROOT / "game_assets" / "textures" / "ui" / "item" / f"{ic}.png"
            if src.is_file():
                shutil.copy2(src, prev / src.name)
        res = []
        t = time.perf_counter()
        for f in ("entity_models.json", "npc_talks.json"):                 # custom_room reads them
            if (ROOT / "game_assets" / "maps" / f).is_file():
                shutil.copy2(ROOT / "game_assets" / "maps" / f, plt.SANDBOX / "game_assets" / "maps" / f)
        for module, args in todo:
            env = [x[4:].split("=", 1) for x in args if x.startswith("ENV:")]
            args = [x for x in args if not x.startswith("ENV:")]
            for k, v in env:
                os.environ[k] = v
            r = plt.run_side(side, module, args)
            for k, _ in env:
                del os.environ[k]
            r["files"] = plt.snapshot()
            res.append(r)
        results[side] = (res, time.perf_counter() - t)
        plt.drop_sandbox()
    diffs = 0
    for (module, args), p, r in zip(todo, results["py"][0], results["rs"][0]):
        problems = []
        if not plt.same_error(p, r):
            problems.append(f"exit {p['code']} vs {r['code']}: py {p['stderr'][-300:]!r} / rs {r['stderr'][-300:]!r}")
        if p["code"] == 0 and p["stdout"] != r["stdout"]:
            problems.append(f"stdout differs:\n  py {p['stdout'][:700]}\n  rs {r['stdout'][:700]}")
        if p["files"] != r["files"]:
            keys = sorted(set(p["files"]) | set(r["files"]))
            bad = [k for k in keys if p["files"].get(k) != r["files"].get(k)]
            problems.append(f"files differ: {bad[:8]}")
            for k in bad[:2]:
                pv, rv = p["files"].get(k), r["files"].get(k)
                if isinstance(pv, bytes) and isinstance(rv, bytes):
                    at = next((j for j in range(min(len(pv), len(rv))) if pv[j] != rv[j]), min(len(pv), len(rv)))
                    problems.append(f"  {k}: sizes {len(pv)} / {len(rv)}, first difference at {at}: py {pv[max(0, at - 40):at + 80]!r} rs {rv[max(0, at - 40):at + 80]!r}")
        if problems:
            diffs += 1
            print(f"DIFF {module} {' '.join(args)}")
            for x in problems:
                print("   ", x)
    n = len(todo)
    ok = sum(1 for p in results["py"][0] if p["code"] == 0)
    if a.verbose:
        for (module, args), p in zip(todo, results["py"][0]):
            print(f"  exit {p['code']}  {module} {' '.join(args)[-90:]}  {(p['stdout'] or p['stderr']).strip()[:150]!r}")
    print(f"{ok} commands succeeded, {n - ok} were refused (same message expected)")
    print(f"{n - diffs} / {n} commands equal (stdout, exit code, files); python {results['py'][1]:.1f} s, rust {results['rs'][1]:.1f} s")
    return 1 if diffs else 0


if __name__ == "__main__":
    raise SystemExit(main())
