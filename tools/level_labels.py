#!/usr/bin/env python3
"""Readable names for every decoded level: writes ``game_assets/maps/level_labels.json``.

The game only names places per area (``b011`` = Cobblestone, ``syscmn/level_area``); single rooms such as
``b011_105a`` have no name of their own. This tool builds a label from what the level contains:

* place name (``game_assets/maps/area_names.json``, exact code first, then the 4-letter group);
* the named characters who stand in it (speaker strings of ``param/region/rNNN/npc_ie``, translated through the
  3DS_Translate workspace ``project.db`` when it is present), e.g. "Dunstan, Gemma";
* the levels whose exits lead into it ("door from b011_001a");
* the variant letter: ``b``/``c``/``d`` levels are overlays of the ``a`` room (same place, other actors). They
  usually have no geometry of their own; the editor borrows the sibling's (all 555 sampled actors of such
  variants lie inside the ``a`` room's bounds);
* ``empty``: no objects and no 3D room at all (358 levels, e.g. every ``c002_*`` level is a 108-byte stub).

    python tools/level_labels.py
"""
from __future__ import annotations

try:
    from tools import local_paths as _lp
except ImportError:  # run as tools/<name>.py
    import local_paths as _lp

import json
import re
import sqlite3
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MAPS = ROOT / "game_assets" / "maps"
OUT = MAPS / "level_labels.json"
BANKS = ROOT / "game_assets" / "text" / "banks" / "param" / "region"
DB = Path(str(_lp.project_db()))

RUBY = re.compile(r"\{ruby:([^|}]*)\|[^}]*\}")


def plain(text: str) -> str:
    return RUBY.sub(r"\1", text).strip()


def short_line(text: str, limit: int = 56) -> str:
    """One readable line of what a character says: tags and the anonymous "*:" speaker dropped, cut at a word."""
    t = re.sub(r"\{[^}]*\}", " ", plain(text))
    t = re.sub(r"^\s*\*\s*[:\uff1a]\s*", "", t)
    t = " ".join(t.split())
    if len(t) <= limit:
        return t
    cut = t[:limit].rsplit(" ", 1)[0].rstrip(",;:-")
    return cut + "\u2026"


def english_names(jp: set[str]) -> dict[str, str]:
    if not DB.is_file() or not jp:
        return {}
    out: dict[str, str] = {}
    con = sqlite3.connect(f"file:{DB.as_posix()}?mode=ro", uri=True)
    try:
        for name in jp:
            row = con.execute(
                "select translation from source where plain=? and translation is not null and translation != '' limit 1",
                (name,),
            ).fetchone()
            if row:
                out[name] = " ".join(row[0].split())
    finally:
        con.close()
    return out


def room_name(level: str) -> str:
    """Town rooms: 0xx are the outdoor areas, 1xx the building interiors their doors lead into (b011_001a has doors
    into all 15 houses b011_101a..115a). Elsewhere the number is just kept."""
    sub = level[5:8]
    if level[0] == "b" and sub.isdigit():
        n = int(sub)
        if n < 100:
            return f"outdoors {n}"
        if n < 200:
            return f"interior {n - 100}"
    return f"area {sub}" if sub.isdigit() else level


def room_donors(map_names: list[str]) -> dict[str, list[str]]:
    """Levels without a room of their own name the map whose room they use in their syscmn/level_map row:
    u16 map ids at +0x0E and +0x10 (0xFFFF = none). Campsites point at the shared camp rooms x001_0NN, story versions
    at their 'a' level (b002_001c -> b002_001a), small rooms at shared x002_* rooms. Agrees with all 263 sibling guesses."""
    import struct

    raw = (ROOT / "game_data" / "packs" / "syscmn" / "level_map.bxon").read_bytes()
    out: dict[str, list[str]] = {}
    for i, name in enumerate(map_names):
        base = 0x2C + i * 28
        if not name or base + 28 > len(raw):
            continue
        ids = struct.unpack_from("<HH", raw, base + 0x0E)
        found = [map_names[d] for d in ids if d != 0xFFFF and d < len(map_names) and map_names[d] and map_names[d] != name]
        if found:
            out[name] = list(dict.fromkeys(found))
    return out


def background_obj(level: str, bch: str | None) -> bool:
    if not bch:
        return False
    rel = Path(bch.replace("\\", "/"))
    try:
        rel = rel.relative_to("game_data")
    except ValueError:
        return False
    folder = ROOT / "game_assets" / "models" / rel.with_suffix("")
    return any(
        (folder / name).is_file() for name in (f"{rel.stem}.obj", f"Map_{level}.obj", f"Map_{level}_cs.obj")
    )


def main() -> int:
    areas = json.loads((MAPS / "area_names.json").read_text(encoding="utf-8"))
    entity = json.loads((MAPS / "entity_models.json").read_text(encoding="utf-8"))
    regions = entity.get("level_regions", {})
    map_names: list[str] = entity.get("maps", [])
    talks = json.loads((MAPS / "npc_talks.json").read_text(encoding="utf-8"))

    # speaker of every region character: talk[N] in the bank location == character id N
    speakers: dict[tuple[int, int], str] = {}
    for bank in BANKS.glob("r*/npc_ie.json"):
        region = int(bank.parent.name[1:])
        for e in json.loads(bank.read_text(encoding="utf-8")).get("entries", []):
            if e.get("role") != "speaker":
                continue
            m = re.match(r"talk\[(\d+)\]", e.get("location", ""))
            if m:
                speakers.setdefault((region, int(m.group(1))), plain(e["text"]))
    english = english_names(set(speakers.values()))

    # first thing every region character says (lowest variant, then line): names the ones with no speaker
    first_line: dict[tuple[int, int], tuple[tuple[int, int], str]] = {}
    for bank in BANKS.glob("r*/npc_ie.json"):
        region = int(bank.parent.name[1:])
        for e in json.loads(bank.read_text(encoding="utf-8")).get("entries", []):
            if e.get("role") != "text":
                continue
            m = re.match(r"talk\[(\d+)\]/variant\[(\d+)\]/line\[(\d+)\]", e.get("location", ""))
            if not m:
                continue
            key, order = (region, int(m.group(1))), (int(m.group(2)), int(m.group(3)))
            if key not in first_line or order < first_line[key][0]:
                first_line[key] = (order, e.get("text", ""))


    scenes: dict[str, dict] = {}
    for path in sorted(MAPS.glob("*/scene.json")):
        scenes[path.parent.name] = json.loads(path.read_text(encoding="utf-8"))

    own_geo = {m: background_obj(m, s.get("background_bch")) for m, s in scenes.items()}
    donors = room_donors(map_names)

    def room_of(m: str) -> str | None:
        """The level whose background mesh the game shows for `m`: its own, else the level_map donor chain."""
        seen = set()
        while m and m not in seen:
            seen.add(m)
            if own_geo.get(m):
                return m
            m = next((d for d in donors.get(m, ()) if own_geo.get(d) or donors.get(d)), None)
        return None

    # exits: who leads into whom
    entered_from: dict[str, list[str]] = defaultdict(list)
    for m, s in scenes.items():
        for o in s.get("objects", []):
            if o.get("kind") != "exit":
                continue
            dest = next((p["value"] for p in o.get("props", []) if p["name"] == "destination map"), None)
            if dest is not None and 0 <= dest < len(map_names):
                target = map_names[dest]
                if target and target != m and m not in entered_from[target]:
                    entered_from[target].append(m)

    out: dict[str, dict] = {}
    for m, s in scenes.items():
        group = m[:4]
        place = areas.get(m) or areas.get(group) or f"unnamed area {group}"
        variant = m[-1] if m[-1].isalpha() else ""
        geometry = m if own_geo[m] else None
        if geometry is None:
            for letter in "abcd":
                sib = m[:-1] + letter
                if sib != m and own_geo.get(sib):
                    geometry = sib
                    break
        if geometry is None:
            # campsites, shared small rooms, ... (level_map donor; a sibling with a room of its own wins: b005_112b)
            geometry = room_of(m)
        region = regions.get(m, -1)
        chars = talks.get("regions", {}).get(str(region + 1), {}).get("characters", {})
        kinds: Counter = Counter()
        names: list[str] = []
        actor_names: dict[str, str] = {}
        actor_lines: dict[str, str] = {}
        for o in s.get("objects", []):
            kinds[o.get("kind")] += 1
            if o.get("kind") != "actor":
                continue
            p = {x["name"]: x["value"] for x in o.get("props", [])}
            ident = p.get("entity id")
            if ident is not None and chars.get(str(ident), {}).get("talks"):
                kinds["npc"] += 1
            name = speakers.get((region + 1, ident)) if ident is not None else None
            if name:
                name = english.get(name, name)
                actor_names[str(ident)] = name
                if name not in names:
                    names.append(name)
            elif ident is not None and (region + 1, ident) in first_line:
                line = short_line(first_line[(region + 1, ident)][1])
                if line:
                    actor_lines[str(ident)] = line
        objects = sum(v for k, v in kinds.items() if k != "npc")
        empty = objects == 0 and geometry is None

        detail: list[str] = []
        if names:
            detail.append(", ".join(names[:3]) + (" +" if len(names) > 3 else ""))
        sources = entered_from.get(m, [])
        if sources:
            shown = [room_name(src) if src[:4] == group else f"{areas.get(src[:4], src[:4])} {room_name(src)}" for src in sources]
            shown = list(dict.fromkeys(shown))
            detail.append("door from " + ", ".join(shown[:2]) + (" +" if len(shown) > 2 else ""))
        if variant and variant != "a":
            detail.append(f"variant {variant} of {m[:-1]}a")
        if empty:
            summary = "empty stub (no objects, no 3D room)"
        else:
            bits = []
            if geometry == m:
                bits.append("3D room")
            elif geometry:
                bits.append(f"room of {geometry}")
            else:
                bits.append("no 3D room (2D mode / script only)")
            if kinds["npc"]:
                bits.append(f"{kinds['npc']} talking NPC" + ("s" if kinds["npc"] != 1 else ""))
            other = kinds["actor"] - kinds["npc"]
            if other:
                bits.append(f"{other} other actor" + ("s" if other != 1 else ""))
            if kinds["exit"]:
                bits.append(f"{kinds['exit']} exit" + ("s" if kinds["exit"] != 1 else ""))
            summary = ", ".join(bits)
        title = f"{place} \u00b7 {room_name(m)}{variant if variant not in ("", "a") else ""}" + (f" \u00b7 {detail[0]}" if detail else "")
        out[m] = {
            "title": title,
            "place": place,
            "group": f"{group} \u00b7 {areas.get(group) or place}",
            "details": detail,
            "summary": summary,
            "geometry": geometry,
            "empty": empty,
            "characters": names,
            "actor_names": actor_names,
            "actor_lines": actor_lines,
            "entered_from": sources,
        }

    OUT.write_text(json.dumps({"format": "DQXI_LEVEL_LABELS", "levels": out}, indent=1, ensure_ascii=False), encoding="utf-8")
    empty = sum(v["empty"] for v in out.values())
    borrowed = sum(1 for k, v in out.items() if v["geometry"] and v["geometry"] != k)
    named = sum(1 for v in out.values() if v["characters"])
    print(f"wrote {OUT}: {len(out)} levels, {empty} empty stubs, {borrowed} borrow a sibling's room, {named} with named characters")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
