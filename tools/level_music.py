#!/usr/bin/env python3
"""Battle stage and battle music of a level, and the music list (docs/agents/EDITOR_LEVEL_EVENTS_PLAN.md EV4).

* **Random-encounter battle stage**: every hero collision triangle (``<bg>_chit.rcb``, 4th u16 of a triangle) carries an
  attribute = row of ``gamecmn/field_material.bxon`` (6 bytes: u16 battle background level id, then footstep sound bytes).
  Emulator-proven (a custom level's floors pointed at row 689 -> ``t031_003a``). Changing the row a retail level
  uses would change every level that shares it, so ``set-stage`` copies each row the level's floors use into a FREE row
  (used by no retail collision file and not taken by the mod yet), sets the battle background there and points the level's
  triangles at the copy. The triangles are written into the level's generated collision
  (``game_assets/maps/<bg>/<bg>_chit.generated.rcb``, which the editor and Save to mod start from).
* **Scripted / boss battles**: ``gamecmn/scenario_battle.bxon`` 64-byte row: ``+0x26`` u16 battle background level id,
  ``+0x33`` u8 BGM id (emulator-proven with a custom boss battle), ``+0x2C`` u8 2D-mode backdrop.
* **2D mode backdrops** are their own pictures, ``2d/battle2/background/<name>_<time><layer>.bch``: 65 names, picked by
  index (``Battle2D_LoadBackgroundModel`` 0x5A5200 -> name table 0x7AE018: 0 ``empty``, 1 ``t0000_a`` ... 64
  ``t0460_a``; ``battlecmn/battle_2d_bg_param`` has one 16-byte row per index). The index sits right beside the 3D stage:
  ``field_material`` byte +2 and ``scenario_battle`` +0x2C, and it pairs with the 3D stage the same way in every retail row
  (t014_001a <-> 19, t021_001a <-> 27 ...). ``set-stage`` / ``scenario-set`` therefore also write it (``--bg2d``; default:
  the backdrop the retail game pairs with that 3D stage). Not emulator-tested yet.
* **Level (field) music**: ``syscmn/level_map`` byte +5 is the level's area; ``gamecmn/level_BGM_group_ref`` (one byte per
  map) picks one of the area's music lists in ``gamecmn/level_BGM_param`` (one row per area, an array of lists, each an
  array of 8-byte entries ``u8 chapter, u8 stage, u8 day BGM, u8 night BGM (0xFF = same), u16 flag, u16 flag``; 0xFF /
  0xFFFF = no condition). The first entry is the default, later ones take over as the story moves on (resolver
  ``Snd_ResolveSceneBgmId`` 0x1F3AC4). Heliodor area 16: list 0 = town (T03 / T04), list 1 = church (T11).
  Emulator-proven: the church's list set to 0x30 -> the sound state's BGM byte (work+8 -> +0x94 -> +4) reads 0x30 in
  the church and still 0x15 in the town. ``gamecmn/gameBGM`` (4 ids per map) is NOT used for this (edited, no change).
  A list is shared by every level of the area that picks it; ``music-get`` names them.
* **BGM ids** are rows of ``syscmn/sound_bgm.bxon``; the u32 there is a sound id ``0x01000000 | n`` of
  ``sound/SndProj-1-SYS.bcsar`` whose sound entry names the stream file (``str/BGM_B03.dspadpcm.bcstm`` for id 48).
  The archive has no string block, so the file name is the only name.

    python -m tools.level_music bgm-list
    python -m tools.level_music stages
    python -m tools.level_music get <level> [--mod mod]
    python -m tools.level_music set-stage <level> --stage <battle background level id> [--mod mod] [--no-stage]
    python -m tools.level_music music-get <level> [--mod mod]
    python -m tools.level_music music-set <level> --bgm ID [--night ID] [--default-only] [--mod mod]
    python -m tools.level_music scenario-get <row> [--mod mod]
    python -m tools.level_music scenario-set <row> [--stage ID] [--bgm ID] [--mod mod]
"""
from __future__ import annotations

import argparse
import json
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

BG_DIR = ROOT / "game_data" / "packs" / "3d" / "bg"
USAGE = ROOT / "game_assets" / "maps" / "field_material_usage.json"
BGM_IDS = ROOT / "game_assets" / "audio" / "bgm_ids.json"
BGM_NAMES = ROOT / "game_assets" / "audio" / "bgm_names.json"
WORK = ROOT / "build" / "level_music"
FM_ROW, SB_ROW = 6, 64
BGM_KIND = {"B": "battle", "F": "field", "T": "town", "D": "dungeon", "E": "event", "S": "story", "W": "world",
            "C": "casino", "M": "mini game", "J": "jingle", "O": "opening", "P": "party", "R": "ride"}


# ----------------------------------------------------------------------------------------------------------------- tables
def _member(pack_path: Path, member: str) -> bytes | None:
    from tools import pack as packlib

    if not pack_path.is_file():
        return None
    p = packlib.Pack.parse(pack_path.read_bytes())
    return next((e.data for e in p.entries if e.name == member), None)


def table(pack: str, member: str, mod: Path | None) -> bytes:
    if mod is not None:
        got = _member(mod / "romfs" / f"{pack}.pack", member)
        if got is not None:
            return got
    return (ROOT / "game_data" / "packs" / pack / member).read_bytes()


def rows(data: bytes, size: int) -> tuple[int, int]:
    """(first row offset, row count) of a flat BXON table."""
    return 0x24 + struct.unpack_from("<I", data, 0x24)[0], struct.unpack_from("<I", data, 0x20)[0]


def stage_table(pack: str, member: str, data: bytes, mod: Path) -> None:
    from tools.export_mod import stage_member

    WORK.mkdir(parents=True, exist_ok=True)
    out = WORK / member
    out.write_bytes(data)
    stage_member(f"{pack}.pack", member, out, mod, work_dir=WORK / "staged")


def level_code(map_id: int, mod: Path | None = None) -> str:
    from tools import level_settings as LS

    lm = LS.level_map_bytes(mod or ROOT / "build" / "__no_mod__")
    base = LS.LM_BASE + map_id * LS.LM_ROW
    if base + 4 > len(lm):
        return f"map {map_id}"
    at = (base + struct.unpack_from("<I", lm, base)[0]) & 0xFFFFFFFF
    return lm[at:at + 24].split(b"\0")[0].decode("ascii", "replace") if at < len(lm) else f"map {map_id}"


# ----------------------------------------------------------------------------------------------------------------- music
def bgm_list(refresh: bool = False) -> list[dict]:
    if BGM_IDS.is_file() and not refresh:
        return json.loads(BGM_IDS.read_text(encoding="utf-8"))
    d = (ROOT / "game_data" / "romfs" / "sound" / "SndProj-1-SYS.bcsar").read_bytes()
    u16 = lambda o: struct.unpack_from("<H", d, o)[0]  # noqa: E731
    u32 = lambda o: struct.unpack_from("<I", d, o)[0]  # noqa: E731
    blocks = {u16(0x14 + 12 * i): u32(0x18 + 12 * i) for i in range(u16(0x10))}
    base = blocks[0x2001] + 8
    refs = {u16(base + 8 * i): base + u32(base + 8 * i + 4) for i in range(8)}

    def tab(t):
        return [t + u32(t + 4 + 8 * i + 4) for i in range(u32(t))]

    sounds, files = tab(refs[0x2100]), tab(refs[0x2106])

    def fname(fid):
        if fid >= len(files):
            return ""
        e = files[fid]
        if u16(e) != 0x220D:                       # internal file: no name
            return ""
        loc = e + u32(e + 4)
        return d[loc:loc + 96].split(b"\0")[0].decode("ascii", "replace")

    sb = table("syscmn", "sound_bgm.bxon", None)
    st, n = rows(sb, 8)
    seconds = {}
    ost = ROOT / "game_assets" / "audio" / "ost.json"
    if ost.is_file():
        for t in json.loads(ost.read_text(encoding="utf-8")).get("bgm", []):
            seconds[t["name"]] = t.get("seconds")
    out = []
    for i in range(n):
        sid = struct.unpack_from("<I", sb, st + 8 * i)[0]
        if sid == 0xFFFFFFFF or sid >> 24 != 1:
            continue
        path = fname(u32(sounds[sid & 0xFFFFFF])) if (sid & 0xFFFFFF) < len(sounds) else ""
        stem = Path(path).name.split(".")[0] if path else f"sound {sid & 0xFFFFFF}"
        kind = BGM_KIND.get(stem[4:5], "") if stem.startswith("BGM_") else ""
        out.append({"id": i, "file": stem, "kind": kind, "seconds": seconds.get(stem),
                    "wav": f"game_assets/audio/romfs/sound/str/{stem}.dspadpcm.wav" if stem.startswith(("BGM_", "ME_")) else None})
    BGM_IDS.parent.mkdir(parents=True, exist_ok=True)
    BGM_IDS.write_text(json.dumps(out, indent=1), encoding="utf-8")
    return out


def bgm_places() -> dict[int, list[str]]:
    """BGM id -> places (area_names.json) whose levels play it by default in retail, most levels first."""
    try:
        areas = json.loads((ROOT / "game_assets" / "maps" / "area_names.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    param = table("gamecmn", "level_BGM_param.bxon", None)
    ref = table("gamecmn", "level_BGM_group_ref.bxon", None)
    rst, rn = rows(ref, 1)
    seen: dict[int, dict[str, int]] = {}
    lists_of: dict[int, list] = {}
    for mid, name, area in _level_rows(None):
        if not name or mid >= rn:
            continue
        place = areas.get(name[:4])
        if not place:
            continue
        if area not in lists_of:
            try:
                lists_of[area] = _lists(param, area)
            except struct.error:
                lists_of[area] = []
        lst = ref[rst + mid]
        if lst >= len(lists_of[area]):
            continue
        at, cnt = lists_of[area][lst]
        if cnt == 0:
            continue
        for b in {param[at + 2], param[at + 3]} - {0xFF}:
            seen.setdefault(b, {})[place] = seen.setdefault(b, {}).get(place, 0) + 1
    return {b: [p for p, _ in sorted(v.items(), key=lambda kv: -kv[1])] for b, v in seen.items()}


# ----------------------------------------------------------------------------------------------------------------- stages
def usage(refresh: bool = False) -> dict[int, list[str]]:
    """field_material row -> retail backgrounds whose hero collision uses it (cached)."""
    if USAGE.is_file() and not refresh:
        return {int(k): v for k, v in json.loads(USAGE.read_text(encoding="utf-8")).items()}
    from tools import rcb_tool

    used: dict[int, set[str]] = {}
    for d in sorted(BG_DIR.iterdir()):
        for kind in ("chit", "yhit", "vhit"):
            f = d / f"{d.name}_{kind}.rcb"
            if not f.is_file():
                continue
            try:
                secs = rcb_tool.sections(f.read_bytes())
            except Exception:                         # noqa: BLE001 - odd files are skipped, not fatal
                continue
            for s in secs:
                for t in s["triangles"]:
                    used.setdefault(t[3], set()).add(d.name)
    out = {k: sorted(v) for k, v in sorted(used.items())}
    USAGE.write_text(json.dumps(out), encoding="utf-8")
    return out


BG2D_NAMES = ["empty", "t0000_a", "t0000_b", "t0010_a", "t0020_a", "t0020_b", "t0030_a", "t0030_b", "t0040_a", "t0040_b",
              "t0050_a", "t0050_b", "t0060_a", "t0070_a", "t0080_a", "t0090_a", "t0100_a", "t0100_b", "t0110_a", "t0130_a",
              "t0140_a", "t0141_a", "t0150_a", "t0160_a", "t0170_a", "t0180_a", "t0181_a", "t0190_a", "t0200_a", "t0210_a",
              "t0230_a", "t0240_a", "t0250_a", "t0251_a", "t0252_a", "t0253_a", "t0260_a", "t0261_a", "t0262_a", "t0270_a",
              "t0270_b", "t0271_a", "t0290_a", "t0300_a", "t0310_a", "t0311_a", "t0320_a", "t0321_a", "t0340_a", "t0350_a",
              "t0360_a", "t0370_b", "t0371_a", "t0371_b", "t0380_b", "t0400_b", "t0400_a", "t0410_a", "t0420_a", "t0421_a",
              "t0430_a", "t0431_a", "t0440_a", "t0450_a", "t0460_a"]   # code.bin 0x7AE018 (index -> name)


def _pairs() -> dict[int, dict[int, int]]:
    """retail 3D stage -> {2D backdrop index: count} from field_material (+0 / +2) and scenario_battle (+0x26 / +0x2C)."""
    out: dict[int, dict[int, int]] = {}
    fm = table("gamecmn", "field_material.bxon", None)
    st, n = rows(fm, FM_ROW)
    for i in range(n):
        stage, b2 = struct.unpack_from("<H", fm, st + FM_ROW * i)[0], fm[st + FM_ROW * i + 2]
        if stage not in (0, 0xFFFF) and b2 < len(BG2D_NAMES):
            out.setdefault(stage, {})[b2] = out.setdefault(stage, {}).get(b2, 0) + 1
    sb = table("gamecmn", "scenario_battle.bxon", None)
    st, n = rows(sb, SB_ROW)
    for i in range(n):
        stage, b2 = struct.unpack_from("<H", sb, st + SB_ROW * i + 0x26)[0], sb[st + SB_ROW * i + 0x2C]
        if stage not in (0, 0xFFFF) and b2 < len(BG2D_NAMES):
            out.setdefault(stage, {})[b2] = out.setdefault(stage, {}).get(b2, 0) + 1
    return out


def bg2d_for_stage(stage: int) -> int | None:
    """The 2D backdrop the retail game uses most with this 3D stage (None: the stage never appears)."""
    c = _pairs().get(stage)
    return max(c.items(), key=lambda kv: kv[1])[0] if c else None


def bg2d_list(mod: Path | None = None) -> list[dict]:
    """The 65 2D-mode backdrops: index, file name, the 3D stages the game pairs them with, and a readable place."""
    by_bg: dict[int, list[int]] = {}
    for stage, c in _pairs().items():
        for b2 in c:
            by_bg.setdefault(b2, []).append(stage)
    st = {s["id"]: s for s in stages(mod)}
    folder = ROOT / "game_data" / "romfs" / "2d" / "battle2" / "background"
    out = []
    for i, name in enumerate(BG2D_NAMES):
        pair = sorted(by_bg.get(i, []), key=lambda k: -_pairs()[k].get(i, 0))
        place = next((st[k]["place"] for k in pair if k in st and st[k].get("place")), None)
        # file = <name without the letter>_<time 1-4><letter>.bch (the loader inserts the time of day)
        stem, _, letter = name.rpartition("_")
        files = sorted(f.name for f in folder.glob(f"{stem}_?{letter}.bch")) if i else []
        out.append({"id": i, "name": name, "stages": pair[:4], "place": place, "files": files})
    return out


def stages(mod: Path | None = None) -> list[dict]:
    """Battle background levels the game uses (field_material + scenario_battle), with how often."""
    fm = table("gamecmn", "field_material.bxon", mod)
    st, n = rows(fm, FM_ROW)
    count: dict[int, int] = {}
    for i in range(n):
        bg = struct.unpack_from("<H", fm, st + FM_ROW * i)[0]
        if bg and bg != 0xFFFF:
            count[bg] = count.get(bg, 0) + 1
    sb = table("gamecmn", "scenario_battle.bxon", mod)
    st, n = rows(sb, SB_ROW)
    for i in range(n):
        bg = struct.unpack_from("<H", sb, st + SB_ROW * i + 0x26)[0]
        if bg and bg != 0xFFFF:
            count[bg] = count.get(bg, 0) + 1
    # a readable name: the place whose floors fight on this stage most often (area_names.json)
    try:
        areas = json.loads((ROOT / "game_assets" / "maps" / "area_names.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        areas = {}
    st, n = rows(fm, FM_ROW)
    where: dict[int, dict[str, int]] = {}
    for row, bgs in usage().items():
        if row >= n:
            continue
        bg = struct.unpack_from("<H", fm, st + FM_ROW * row)[0]
        for b in bgs:
            name = areas.get(b) or areas.get(b[:4])
            if name:
                where.setdefault(bg, {})[name] = where.setdefault(bg, {}).get(name, 0) + 1
    out = []
    for k, v in sorted(count.items()):
        places = sorted(where.get(k, {}).items(), key=lambda kv: -kv[1])
        out.append({"id": k, "level": level_code(k, mod), "uses": v, "place": places[0][0] if places else None,
                    "places": [p for p, _ in places[:4]], "bg2d": bg2d_for_stage(k)})
    return out


def _chit(level: str) -> tuple[str, bytes]:
    from tools import collision_gen, rcb_tool

    bg = rcb_tool.bg_name(level)
    return bg, collision_gen.base_rcb(bg, "chit")


def _floor_attrs(data: bytes) -> dict[int, int]:
    """attribute -> number of up-facing triangles using it."""
    from tools import rcb_tool

    out: dict[int, int] = {}
    for s in rcb_tool.sections(data):
        v = s["vertices"]
        for a, b, c, attr in s["triangles"]:
            if max(a, b, c) >= len(v):
                continue
            p, q, r = v[a], v[b], v[c]
            ny = (q[2] - p[2]) * (r[0] - p[0]) - (q[0] - p[0]) * (r[2] - p[2])
            if ny > 1e-9:
                out[attr] = out.get(attr, 0) + 1
    return out


def get(level: str, mod: Path) -> dict:
    try:
        bg, data = _chit(level)
    except (OSError, SystemExit, ValueError, KeyError) as exc:
        # 2D-only levels (no 3D floor): field battles there take their backdrop from elsewhere (not decoded)
        return {"level": level, "bg": None, "floors": [], "stage": None, "bg2d": None, "stage_level": None,
                "no_3d_floor": True, "why": str(exc)[:200]}
    fm = table("gamecmn", "field_material.bxon", mod)
    st, n = rows(fm, FM_ROW)
    floors = []
    for attr, cnt in sorted(_floor_attrs(data).items(), key=lambda kv: -kv[1]):
        stage = struct.unpack_from("<H", fm, st + FM_ROW * attr)[0] if attr < n else None
        b2 = fm[st + FM_ROW * attr + 2] if attr < n else None
        floors.append({"attribute": attr, "triangles": cnt, "stage": stage, "bg2d": b2,
                       "stage_level": level_code(stage, mod) if stage not in (None, 0, 0xFFFF) else None})
    main = floors[0]["stage"] if floors else None
    return {"level": level, "bg": bg, "floors": floors, "stage": main, "bg2d": floors[0]["bg2d"] if floors else None,
            "stage_level": level_code(main, mod) if main not in (None, 0, 0xFFFF) else None,
            "generated_collision": (ROOT / "game_assets" / "maps" / bg / f"{bg}_chit.generated.rcb").is_file()}


def free_rows(fm: bytes, retail: bytes) -> list[int]:
    """Rows no retail collision file uses and the mod has not taken yet (from the end, away from retail ones)."""
    st, n = rows(fm, FM_ROW)
    rst, _ = rows(retail, FM_ROW)
    used = usage()
    return [i for i in range(n - 1, 0, -1)
            if i not in used and fm[st + FM_ROW * i:st + FM_ROW * (i + 1)] == retail[rst + FM_ROW * i:rst + FM_ROW * (i + 1)]]


def set_stage(level: str, stage: int, mod: Path, stage_files: bool = True, bg2d: int | None = None) -> dict:
    """Point the level's floors at ``stage`` (3D) and ``bg2d`` (2D mode backdrop; default: the retail pair of stage)."""
    if bg2d is None:
        bg2d = bg2d_for_stage(stage)
    from tools import collision_gen

    bg, data = _chit(level)
    fm = bytearray(table("gamecmn", "field_material.bxon", mod))
    retail = (ROOT / "game_data" / "packs" / "gamecmn" / "field_material.bxon").read_bytes()
    st, n = rows(bytes(fm), FM_ROW)
    used = usage()
    attrs = sorted(_floor_attrs(data))
    remap: dict[int, int] = {}
    free = free_rows(bytes(fm), retail)
    for a in attrs:
        if a >= n or struct.unpack_from("<H", fm, st + FM_ROW * a)[0] == 0xFFFF:
            continue                                   # no battles on this ground (0xFFFF): leave it so
        # a row only this level uses (a free row we took earlier) can be changed in place
        if a not in used and fm[st + FM_ROW * a:st + FM_ROW * (a + 1)] != retail[st + FM_ROW * a:st + FM_ROW * (a + 1)]:
            struct.pack_into("<H", fm, st + FM_ROW * a, stage)
            if bg2d is not None:
                fm[st + FM_ROW * a + 2] = bg2d
            remap[a] = a
            continue
        if not free:
            raise SystemExit("no free field_material row left (grow the table with tools/table_extend.py)")
        r = free.pop(0)
        fm[st + FM_ROW * r:st + FM_ROW * (r + 1)] = fm[st + FM_ROW * a:st + FM_ROW * (a + 1)]
        struct.pack_into("<H", fm, st + FM_ROW * r, stage)
        if bg2d is not None:
            fm[st + FM_ROW * r + 2] = bg2d
        remap[a] = r
    # rewrite the triangle attributes in place (4th u16 of every triangle)
    from tools import rcb_tool

    out = bytearray(data)
    changed = 0
    for s in rcb_tool.sections(data):
        ia = struct.unpack_from("<I", data, s["header"] + 12)[0]
        for k, t in enumerate(s["triangles"]):
            if t[3] in remap and remap[t[3]] != t[3]:
                struct.pack_into("<H", out, ia + 8 * k + 6, remap[t[3]])
                changed += 1
    g = collision_gen.generated_path(bg, "chit")
    g.parent.mkdir(parents=True, exist_ok=True)
    g.write_bytes(bytes(out))
    # the monster file must exist next to it: copy retail when there is no generated one yet
    # the monster file belongs next to it when the level has one (fields have no _yhit): copy retail if not generated yet
    retail_y = ROOT / "game_data" / "packs" / "3d" / "bg" / bg / f"{bg}_yhit.rcb"
    gy = collision_gen.generated_path(bg, "yhit")
    if retail_y.is_file() and not gy.is_file():
        gy.write_bytes(retail_y.read_bytes())
    stage_table("gamecmn", "field_material.bxon", bytes(fm), mod)
    if stage_files:
        from tools.export_mod import stage_member

        for kind in ("chit", "yhit"):
            if collision_gen.generated_path(bg, kind).is_file():
                stage_member(f"3d/bg/{bg}.pack", f"{bg}_{kind}.rcb", collision_gen.generated_path(bg, kind), mod,
                             work_dir=WORK / "staged")
    res = get(level, mod)
    res.update({"remap": {str(k): v for k, v in remap.items()}, "triangles_changed": changed})
    return res


# ----------------------------------------------------------------------------------------------------------------- level music
def _lists(param: bytes, area: int) -> list[tuple[int, int]]:
    """(offset of first entry, entry count) of every music list of an area row."""
    base = 0x2C + 12 * area
    n, rel = struct.unpack_from("<Ii", param, base)
    arr = base + 4 + rel
    out = []
    for k in range(n if n < 64 else 0):
        c, r = struct.unpack_from("<Ii", param, arr + 8 * k)
        out.append((arr + 8 * k + 4 + r, c))
    return out


def _level_rows(mod: Path | None):
    from tools import level_settings as LS

    lm = LS.level_map_bytes(mod or ROOT / "build" / "__no_mod__")
    for i in range(1454):
        base = LS.LM_BASE + i * LS.LM_ROW
        at = (base + struct.unpack_from("<I", lm, base)[0]) & 0xFFFFFFFF
        name = lm[at:at + 24].split(b"\0")[0].decode("ascii", "replace") if at < len(lm) else ""
        yield i, name, lm[base + 5]


def music_get(level: str, mod: Path) -> dict:
    param = table("gamecmn", "level_BGM_param.bxon", mod)
    ref = table("gamecmn", "level_BGM_group_ref.bxon", mod)
    rst, _ = rows(ref, 1)
    rows_ = list(_level_rows(mod))
    mine = next((r for r in rows_ if r[1] == level), None)
    if mine is None:
        raise SystemExit(f"{level} has no row in syscmn/level_map")
    mid, _n, area = mine
    lst = ref[rst + mid]
    lists = _lists(param, area)
    if lst >= len(lists):
        return {"level": level, "map_id": mid, "area": area, "list": lst, "entries": [], "shared_with": []}
    at, cnt = lists[lst]
    entries = []
    for k in range(cnt):
        e = param[at + 8 * k:at + 8 * k + 8]
        f1, f2 = struct.unpack_from("<HH", e, 4)
        entries.append({"chapter": None if e[0] == 0xFF else e[0], "stage": None if e[1] == 0xFF else e[1],
                        "day": e[2], "night": None if e[3] == 0xFF else e[3],
                        "flag": None if f1 == 0xFFFF else f1, "flag2": None if f2 == 0xFFFF else f2})
    shared = [n for i, n, a in rows_ if a == area and ref[rst + i] == lst and n != level and n]
    return {"level": level, "map_id": mid, "area": area, "list": lst, "entries": entries,
            "bgm": entries[0]["day"] if entries else None, "night": entries[0]["night"] if entries else None,
            "shared_with": shared}


def music_set(level: str, mod: Path, bgm: int, night: int | None, default_only: bool) -> dict:
    info = music_get(level, mod)
    param = bytearray(table("gamecmn", "level_BGM_param.bxon", mod))
    lists = _lists(bytes(param), info["area"])
    if info["list"] >= len(lists):
        raise SystemExit(f"{level}: its music list {info['list']} does not exist in area {info['area']}")
    at, cnt = lists[info["list"]]
    for k in range(1 if default_only else cnt):
        param[at + 8 * k + 2] = bgm & 0xFF
        param[at + 8 * k + 3] = 0xFF if night is None else night & 0xFF
    stage_table("gamecmn", "level_BGM_param.bxon", bytes(param), mod)
    return music_get(level, mod)


# ----------------------------------------------------------------------------------------------------------------- scenario
def scenario_get(row: int, mod: Path) -> dict:
    sb = table("gamecmn", "scenario_battle.bxon", mod)
    st, n = rows(sb, SB_ROW)
    if row >= n:
        raise SystemExit(f"scenario_battle has {n} rows")
    base = st + SB_ROW * row
    stage = struct.unpack_from("<H", sb, base + 0x26)[0]
    return {"row": row, "stage": stage, "stage_level": level_code(stage, mod) if stage not in (0, 0xFFFF) else None,
            "bgm": sb[base + 0x33], "bg2d": sb[base + 0x2C]}


def scenario_set(row: int, mod: Path, stage: int | None, bgm: int | None, bg2d: int | None = None) -> dict:
    sb = bytearray(table("gamecmn", "scenario_battle.bxon", mod))
    st, n = rows(bytes(sb), SB_ROW)
    if row >= n:
        raise SystemExit(f"scenario_battle has {n} rows")
    base = st + SB_ROW * row
    if stage is not None:
        struct.pack_into("<H", sb, base + 0x26, stage)
        if bg2d is None:
            bg2d = bg2d_for_stage(stage)
    if bg2d is not None:
        sb[base + 0x2C] = bg2d & 0xFF
    if bgm is not None:
        sb[base + 0x33] = bgm & 0xFF
    stage_table("gamecmn", "scenario_battle.bxon", bytes(sb), mod)
    return scenario_get(row, mod)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("cmd", choices=["bgm-list", "bg2d-list", "stages", "get", "set-stage", "scenario-get", "scenario-set", "usage", "music-get", "music-set"])
    ap.add_argument("target", nargs="?")
    ap.add_argument("--mod", type=Path, default=ROOT / "mod")
    ap.add_argument("--stage", type=int)
    ap.add_argument("--bgm", type=int)
    ap.add_argument("--bg2d", type=int, help="2D mode backdrop index (default: the one the game pairs with --stage)")
    ap.add_argument("--no-stage", action="store_true", help="set-stage: write the generated collision but do not stage it")
    ap.add_argument("--refresh", action="store_true")
    ap.add_argument("--night", type=int)
    ap.add_argument("--default-only", action="store_true", help="music-set: change only the default entry, keep the story ones")
    a = ap.parse_args()
    if a.cmd == "bgm-list":
        places = bgm_places()
        out = [dict(t, places=places.get(t["id"], [])[:4]) for t in bgm_list(a.refresh)]
        # the Audio page names its music tracks from this copy (kind + where each plays)
        BGM_NAMES.write_text(json.dumps(out, indent=1, ensure_ascii=False), encoding="utf-8")
    elif a.cmd == "usage":
        out = {"rows": len(usage(a.refresh))}
    elif a.cmd == "bg2d-list":
        out = bg2d_list(a.mod)
    elif a.cmd == "stages":
        out = stages(a.mod)
    elif a.cmd == "get":
        out = get(a.target, a.mod)
    elif a.cmd == "set-stage":
        if a.stage is None:
            raise SystemExit("set-stage needs --stage")
        out = set_stage(a.target, a.stage, a.mod, not a.no_stage, a.bg2d)
    elif a.cmd == "music-get":
        out = music_get(a.target, a.mod)
    elif a.cmd == "music-set":
        if a.bgm is None:
            raise SystemExit("music-set needs --bgm")
        out = music_set(a.target, a.mod, a.bgm, a.night, a.default_only)
    elif a.cmd == "scenario-get":
        out = scenario_get(int(a.target), a.mod)
    else:
        out = scenario_set(int(a.target), a.mod, a.stage, a.bgm, a.bg2d)
    print(json.dumps(out, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
