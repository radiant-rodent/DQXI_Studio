"""Index which script code a level and its nodes run, for the Level Editor (3D and 2D).

Writes game_assets/maps/script_links.json from the decompiled area scripts
(game_assets/scripts/packs/script/<area>/script.decompiled.nut) and the exported levels
(game_assets/maps/<level>/scene.json, scene2d.json):

* areas: every script pack's functions (name -> line) and, for the engine entry points
  (TrgRCommand, TrgEvent, TrgMapJumpEvent, ...), the line of each `type == N` branch;
* rcommand: what script/common.TrgRCommand(type) starts for each interaction type,
  with the line of that handler;
* levels: per level its map id (row of syscmn/level_map), its script packs and every line of
  any script that compares a map id with this level's id; the RCommand type of each gimmick
  record (3D record offset / 2D record offset) and the exits of other levels that arrive at
  each of its locators.

How the engine calls scripts (read from the decompiled scripts, docs/reference/LEVEL_FORMAT.md):
* pressing A on an interactable runs <area>.TrgRCommand(type); an area that has no branch for
  the type (or returns without starting an event) falls back to common.TrgRCommand;
* walking into an exit runs <area>.TrgMapJumpEvent(map_id, locator, ...), then base.MapJumpEvent;
* the `+0x1B8` (3D) / `+0xC0` (2D) records are arrival points (locators): the low byte of their
  id equals the locator of the exits that lead there (622 of 643 exits with locator >= 4 match,
  42 for a random level). They do not run a script themselves.
* TrgEvent(type) is fired by event volumes whose record is not decoded yet, so no node links to it;
  the level section lists its branches instead.

Usage: python tools/script_links.py
"""
from __future__ import annotations

import json
import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ROOT / "game_assets/scripts/packs/script"
MAPS = ROOT / "game_assets/maps"
OUT = MAPS / "script_links.json"

ENTRY = ("TrgRCommand", "TrgEvent", "TrgMapJumpEvent", "TrgFloorMapJumpEvent", "TrgCommand",
         "TrgBookIDCommand", "OnPreSetupLevel", "OnSetupScene", "OnBeginScene", "OnBattleEnd",
         "OnCutSceneEnd", "OnInnMapJumpEvent")

# script/common.TrgRCommand types (names from the handlers it starts)
FUNC_RE = re.compile(r"^\s*function\s+(\w+)\s*\(")
TYPE_RE = re.compile(r"\btype\s*==\s*(\d+)")
MAPCMP_RE = re.compile(r"\b(\w*map\w*|now_id)\s*==\s*(\d+)")
START_RE = re.compile(r"StartEvent(?:Arg)?\(\s*([\w.]+)")


def parse_script(path: Path) -> dict:
    lines = path.read_text(encoding="utf8", errors="replace").splitlines()
    funcs: dict[str, int] = {}
    order: list[tuple[str, int]] = []
    for n, line in enumerate(lines, 1):
        m = FUNC_RE.match(line)
        if m and m.group(1) not in funcs:
            funcs[m.group(1)] = n
            order.append((m.group(1), n))
    bounds = {name: (start, (order[i + 1][1] - 1) if i + 1 < len(order) else len(lines))
              for i, (name, start) in enumerate(order)}
    entries = {}
    for name in ENTRY:
        if name not in bounds:
            continue
        a, b = bounds[name]
        types: dict[str, int] = {}
        for n in range(a, b + 1):
            for m in TYPE_RE.finditer(lines[n - 1]):
                types.setdefault(m.group(1), n)
        entries[name] = {"line": a, "types": types}
    mentions = []
    for n, line in enumerate(lines, 1):
        for m in MAPCMP_RE.finditer(line):
            fn = next((f for f, (a, b) in bounds.items() if a <= n <= b), "")
            mentions.append((int(m.group(2)), n, fn, line.strip()[:120]))
    return {"lines": lines, "functions": funcs, "bounds": bounds, "entries": entries, "mentions": mentions}


def common_rcommand(common: dict, packs: dict) -> dict:
    """type -> {handler, line (branch in common), area/handler_line (where the handler is)}"""
    ent = common["entries"].get("TrgRCommand")
    if not ent:
        return {}
    a, b = common["bounds"]["TrgRCommand"]
    lines = common["lines"]
    out = {}
    types = sorted(ent["types"].items(), key=lambda kv: kv[1])
    for i, (t, line) in enumerate(types):
        end = types[i + 1][1] if i + 1 < len(types) else b
        handlers = []
        for n in range(line, end):
            for m in START_RE.finditer(lines[n - 1]):
                h = m.group(1).split(".")[-1]
                if h not in handlers:
                    handlers.append(h)
        h = handlers[0] if handlers else ""
        where = next((p for p in ("common", "base") if h in packs.get(p, {}).get("functions", {})), "")
        out[t] = {"handler": h, "others": handlers[1:], "line": line,
                  "area": where, "handler_line": packs[where]["functions"][h] if where else 0}
    return out


def level_map_ids() -> dict[str, int]:
    rows = json.loads((ROOT / "game_assets/tables/packs/syscmn/level_map.json").read_text(encoding="utf8"))["root"]
    ids = {}
    for i, r in enumerate(rows):
        p = r.get("+0x00", {}).get("$preview")
        if p:
            name = bytes.fromhex(p).split(b"\0")[0].decode("ascii", "replace")
            if name and name not in ids:
                ids[name] = i
    return ids


def gimmick_type_3d(obj: dict, raw: bytes | None) -> tuple[int, str] | None:
    """RCommand type of a 3D gimmick record and how it is known."""
    arr = re.findall(r"\+0x[0-9A-Fa-f]+", obj.get("path", ""))
    arr = arr[-1].upper().replace("0X", "0x") if arr else ""
    fixed = {"+0x230": (0, "treasure chest"), "+0x240": (8, "pot / barrel"), "+0x248": (2, "door"),
             "+0x250": (2, "double door"), "+0x260": (2, "gate"), "+0x268": (7, "dresser / wardrobe"),
             "+0x270": (7, "drawer"), "+0x280": (13, "signboard"), "+0x298": (14, "sparkly spot"),
             "+0x2A0": (15, "bookshelf")}
    if arr in fixed:
        t, what = fixed[arr]
        return t, f"{what} (by object kind)"
    return None


TYPES_2D = {"+0x110": (0, "chest"), "+0x120": (8, "pot"), "+0x128": (2, "door"), "+0x130": (2, "double door"),
            "+0x138": (2, "gate"), "+0x140": (7, "dresser"), "+0x148": (7, "wardrobe"), "+0x150": (7, "drawer"),
            "+0x158": (13, "signboard"), "+0x168": (14, "sparkly spot"), "+0x170": (15, "bookshelf")}


def main() -> int:
    packs: dict[str, dict] = {}
    for d in sorted(os.listdir(SCRIPTS)):
        p = SCRIPTS / d / "script.decompiled.nut"
        if p.exists():
            packs[d] = parse_script(p)
    rcmd = common_rcommand(packs["common"], packs) if "common" in packs else {}
    ids = level_map_ids()
    by_id: dict[int, list] = {}
    for area, s in packs.items():
        for mid, line, fn, text in s["mentions"]:
            by_id.setdefault(mid, []).append({"area": area, "line": line, "function": fn, "text": text})

    levels: dict[str, dict] = {}
    locators: dict[str, list] = {}  # destination level -> incoming exits
    name_of = {v: k for k, v in ids.items()}
    for lv in sorted(os.listdir(MAPS)):
        if not (MAPS / lv).is_dir():
            continue
        entry: dict = {"map_id": ids.get(lv), "scripts": [], "mentions": [], "gimmicks3d": {}, "gimmicks2d": {}}
        prefix = lv.split("_")[0] if re.match(r"^[a-z]\d{3}_", lv) else lv.rsplit("_", 1)[0]
        for cand in (prefix, prefix + "c"):
            if cand in packs:
                entry["scripts"].append(cand)
        if entry["map_id"] is not None:
            entry["mentions"] = by_id.get(entry["map_id"], [])
            for m in entry["mentions"]:
                if m["area"] not in entry["scripts"]:
                    entry["scripts"].append(m["area"])
        scene = MAPS / lv / "scene.json"
        if scene.exists():
            doc = json.loads(scene.read_text(encoding="utf8"))
            src = MAPS / lv / "level3d.source.bxon"
            raw = src.read_bytes() if src.exists() else None
            for o in doc.get("objects", []):
                if o.get("kind") == "gimmick":
                    t = gimmick_type_3d(o, raw)
                    if t:
                        entry["gimmicks3d"][o["record_offset"].lower()] = {"type": t[0], "basis": t[1]}
                elif o.get("kind") == "exit":
                    pv = {p["name"]: p["value"] for p in o.get("props", [])}
                    dst = name_of.get(pv.get("destination map"))
                    if dst:
                        locators.setdefault(dst, []).append({"from": lv, "record": o["record_offset"], "locator": pv.get("locator", 0) & 0xFF, "view": "3d"})
        scene2 = MAPS / lv / "scene2d.json"
        if scene2.exists():
            doc = json.loads(scene2.read_text(encoding="utf8"))
            src2 = MAPS / lv / "level2d.bxon"
            raw2 = src2.read_bytes() if src2.exists() else None
            entry["locators2d"] = {}
            for o in doc.get("objects", []):
                if o.get("kind") == "trigger" and raw2 is not None and o.get("array", "").upper() == "+0XC0":
                    off = int(o["record_offset"], 16)
                    entry["locators2d"][o["record_offset"].lower()] = raw2[off + 0x19]
                arr = o.get("array", "").upper().replace("0X", "0x")
                if o.get("kind") == "gimmick" and arr in TYPES_2D:
                    t, what = TYPES_2D[arr]
                    entry["gimmicks2d"][o["record_offset"].lower()] = {"type": t, "basis": f"{what} (by object kind)"}
                elif o.get("kind") == "gimmick" and arr == "+0x160":
                    t, what = (13, "signboard") if o.get("label") == "Signboard" else (None, "")
                    if t is not None:
                        entry["gimmicks2d"][o["record_offset"].lower()] = {"type": t, "basis": f"{what} (by object kind)"}
        levels[lv] = entry
    for lv, inc in locators.items():
        if lv in levels:
            levels[lv]["arrivals"] = inc

    areas = {a: {"functions": s["functions"], "entries": s["entries"]} for a, s in packs.items()}
    OUT.write_text(json.dumps({"format": "DQXI_SCRIPT_LINKS", "areas": areas, "rcommand": rcmd, "levels": levels},
                              separators=(",", ":")), encoding="utf8")
    n_g = sum(len(l["gimmicks3d"]) + len(l["gimmicks2d"]) for l in levels.values())
    print(f"{OUT.relative_to(ROOT)}: {len(areas)} script packs, {len(rcmd)} RCommand types, {len(levels)} levels, {n_g} gimmicks linked")
    return 0


if __name__ == "__main__":
    sys.exit(main())
