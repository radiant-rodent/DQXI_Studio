#!/usr/bin/env python3
"""Level events without writing script: triggers, cutscene steps and "visible when" rules, compiled to Squirrel.

docs/agents/EDITOR_LEVEL_EVENTS_PLAN.md (event builder, EV5-EV7).

A level's events live in ``editor_projects/events/<level>.json``::

    {"events": [{"name": "Boss fight",
                 "trigger": {"kind": "talk", "actor": 85}            # press A on character 85 (npc_list row)
                          | {"kind": "step_on", "map": 17, "locator": 99}    # walk into the exit that leads there
                          | {"kind": "enter"},                        # the level loads
                 "only_if": [{"flag": 640, "op": "==", "value": 0}],
                 "steps": [{"do": "stop_music", "frames": 20}, {"do": "turn", "who": 0, "to": 85}, ...]}],
     "conditions": [{"actor": 85, "visible_if": [{"flag": 640, "op": "==", "value": 0}]}],
     "exits": [{"map": 108, "locator": 23, "works_if": [{"flag": 640, "op": "!=", "value": 0}]}]}

Steps (``do``): say, ask (yes / no step lists), sound, music, stop_music, shake, flash, fade_out, fade_in, wait, zoom,
screen_effect, turn, show, hide, set_flag, give_item, battle (scenario row + flag set on a win), warp, if (flag test with
then / else lists), script (one raw line, for experts).

2D mode (16-bit view). The game runs the same area script in both modes; retail scripts call the 3D command and its
2D twin one after the other (``ActorTurnTarget`` + ``Actor2DTurnTarget``, ``ActorSetCollide`` + ``Actor2DSetCollide``,
``CameraShake`` + ``Camera2DShake``), each a no-op in the other mode, so every step here does the same. ``zoom`` has no 2D
twin (3D only); ``GetDisplayMode()`` is 1 in 3D and 0 in 2D.

How it reaches the game. The engine calls the area script's entry points; the area script is shared by every level of
the area (``syscmn/level_map`` byte +5 picks the area: a cloned slot that copied d001's row runs ``d001``).
So ``build`` collects the events of ALL levels of the area, writes them as ``LE_*`` functions guarded by
``GetLevelMapID()``, and puts one call at the start of ``OnBeginScene``, ``OnBattleEnd``, ``TrgRCommand`` and
``TrgMapJumpEvent`` (added when the area has none). The base is the retail script, or ``build/event_edits/<area>.nut``
when the Yes / No answer editor (``tools/event_actions.py``) changed the area. Proven patterns (emulator):
``TrgMapJumpEvent`` + ``CatchEvent()`` turns an exit into a trigger with no jump; ``OnBeginScene`` hides actors and
starts an event; ``OnBattleEnd`` + ``GetScenarioBattleID`` reacts to a won scenario battle.

    python -m tools.level_events show <level>                 the level's events + its area and map id (JSON)
    python -m tools.level_events build <level> [--stage] [--mod mod]   compile the area script (and pack it into the mod)
    python -m tools.level_events preview <level>              print the generated Squirrel only
    python -m tools.level_events steps                        the step / trigger catalogue (JSON, for the editor)
"""
from __future__ import annotations

import argparse
import json
import re
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import os

EVENTS = Path(os.environ.get("LEVEL_EVENTS_DIR") or ROOT / "editor_projects" / "events")
OUT = ROOT / "build" / "level_events"
RETAIL_NUT = ROOT / "game_assets" / "scripts" / "packs" / "script"
EDITS = ROOT / "build" / "event_edits"
HOOKS = ("OnBeginScene", "OnBattleEnd", "TrgRCommand", "TrgMapJumpEvent")
HOOK_SIG = {"OnBeginScene": "()", "OnBattleEnd": "()", "TrgRCommand": "(type)",
            "TrgMapJumpEvent": "(map_id, locator, jump_type, fade_time)"}

# what the editor offers; "fields": name -> (type, default, label)
STEPS = {
    "say": {"label": "Show dialogue", "fields": {"actor": ["actor", 0, "Speaker"], "block": ["text", "", "Block (empty = first)"]}},
    "ask": {"label": "Ask yes / no", "fields": {"actor": ["actor", 0, "Speaker"]}, "branches": ["yes", "no"]},
    "sound": {"label": "Play sound effect", "fields": {"se": ["se", 264, "Sound"]}},
    "music": {"label": "Play music", "fields": {"bgm": ["bgm", 7, "Music"]}},
    "stop_music": {"label": "Stop music", "fields": {"frames": ["int", 20, "Fade frames"]}},
    "shake": {"label": "Shake camera", "fields": {"power": ["float", 0.3, "Power (3D)"], "power2d": ["float", 4.0, "Power (2D, pixels)"], "speed": ["float", 5.0, "Speed"], "frames": ["int", 20, "Frames"]}},
    "flash": {"label": "Flash white", "fields": {"frames": ["int", 4, "Frames"]}},
    "fade_out": {"label": "Fade to black", "fields": {"frames": ["int", 15, "Frames"]}},
    "fade_in": {"label": "Fade in from black", "fields": {"frames": ["int", 15, "Frames"]}},
    "wait": {"label": "Wait", "fields": {"frames": ["int", 30, "Frames (30 = 1 s)"]}},
    "zoom": {"label": "Camera zoom", "only3d": True, "fields": {"zoom": ["int", 28, "Zoom (retail 24-32)"], "frames": ["int", 30, "Frames"]}},
    "screen_effect": {"label": "Screen effect", "fields": {"effect": ["int", 2, "Effect (2 sepia, 0 / 255 off)"], "frames": ["int", 0, "Frames"]}},
    "turn": {"label": "Turn to face", "fields": {"who": ["actor", 0, "Who"], "to": ["actor", 0, "Towards"]}},
    "show": {"label": "Show character", "fields": {"actor": ["actor", 0, "Character"]}},
    "hide": {"label": "Hide character", "fields": {"actor": ["actor", 0, "Character"]}},
    "set_flag": {"label": "Set flag", "fields": {"flag": ["flag", 0, "Flag"], "value": ["int", 1, "Value"]}},
    "give_item": {"label": "Give item", "fields": {"item": ["item", 1, "Item"], "count": ["int", 1, "Count"]}},
    "battle": {"label": "Start battle", "fields": {"scenario": ["int", 304, "Scenario battle row"], "win_flag": ["flag", 0, "On a win set flag"], "win_value": ["int", 1, "to"]}},
    "warp": {"label": "Go to level", "fields": {"map": ["map", 0, "Level"], "locator": ["int", 0, "Arrival point"]}},
    "if": {"label": "If flag", "fields": {"flag": ["flag", 0, "Flag"], "op": ["op", "==", "is"], "value": ["int", 0, "Value"]}, "branches": ["then", "else"]},
    "script": {"label": "Script line (expert)", "fields": {"code": ["text", "", "Squirrel"]}},
}
TRIGGERS = {
    "talk": {"label": "Talk to / examine a character", "fields": {"actor": ["actor", 0, "Character"]}},
    "step_on": {"label": "Walk into an exit / trigger area", "fields": {"map": ["map", 0, "Exit leads to"], "locator": ["int", 0, "Locator"]}},
    "enter": {"label": "When the level loads", "fields": {}},
}
OPS = ("==", "!=", ">=", "<=", ">", "<")


# ----------------------------------------------------------------------------------------------------------------- data
def events_path(level: str) -> Path:
    return EVENTS / f"{level}.json"


def load(level: str) -> dict:
    try:
        d = json.loads(events_path(level).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        d = {}
    d.setdefault("events", [])
    d.setdefault("conditions", [])
    d.setdefault("exits", [])
    return d


def _level_map(mod: Path) -> bytes:
    from tools import level_settings as LS

    return LS.level_map_bytes(mod)


def _rows(lm: bytes):
    from tools import level_settings as LS

    for i in range(1454):
        base = LS.LM_BASE + i * LS.LM_ROW
        if base + LS.LM_ROW > len(lm):
            break
        at = (base + struct.unpack_from("<I", lm, base)[0]) & 0xFFFFFFFF
        name = lm[at:at + 24].split(b"\0")[0].decode("ascii", "replace") if at < len(lm) else ""
        yield i, name, lm[base + 5]


def area_table() -> dict[int, str]:
    """level_map area byte (+5) -> area script name: the code prefix most retail levels of that area have."""
    from collections import Counter

    lm = _level_map(ROOT / "build" / "__no_mod__")
    votes: dict[int, Counter] = {}
    for _i, name, area in _rows(lm):
        if re.match(r"^[a-z]\d{3}_\d{3}[a-z]$", name):
            votes.setdefault(area, Counter())[name[:4]] += 1
    out = {}
    for area, c in votes.items():
        for prefix, _n in c.most_common():
            if (RETAIL_NUT / prefix / "script.decompiled.nut").is_file():
                out[area] = prefix
                break
    return out


def level_info(level: str, mod: Path) -> dict:
    lm = _level_map(mod)
    table = area_table()
    for i, name, area in _rows(lm):
        if name == level:
            return {"level": level, "map_id": i, "area_byte": area, "area": table.get(area)}
    raise SystemExit(f"{level} has no row in syscmn/level_map")


def area_levels(area: str, mod: Path) -> list[dict]:
    """Every level of an area script that has an events file."""
    out = []
    if not EVENTS.is_dir():
        return out
    for f in sorted(EVENTS.glob("*.json")):
        try:
            info = level_info(f.stem, mod)
        except SystemExit:
            continue
        if info["area"] == area:
            info["events"] = load(f.stem)
            out.append(info)
    return out


# ----------------------------------------------------------------------------------------------------------------- codegen
def _int(v, default=0) -> int:
    try:
        return int(v)
    except (TypeError, ValueError):
        return default


def _num(v, default=0.0) -> str:
    try:
        f = float(v)
    except (TypeError, ValueError):
        f = default
    return repr(f) if not f.is_integer() else f"{f:.1f}"


def _str(v) -> str:
    return json.dumps(str(v or ""), ensure_ascii=False)


def cond_expr(conds: list[dict]) -> str:
    parts = []
    for c in conds or []:
        op = c.get("op", "==")
        if op not in OPS:
            op = "=="
        parts.append(f"GetGlobalGameFlag({_int(c.get('flag'))}) {op} {_int(c.get('value'))}")
    return " && ".join(parts) if parts else "true"


def _actor(a) -> str:
    a = _int(a)
    return "GetActorID(0)" if a == 0 else f"GetActorID({a})"


_ASK = [0]


def steps_code(steps: list[dict], ind: str, battles: list[dict]) -> list[str]:
    out: list[str] = []
    for s in steps or []:
        d = s.get("do")
        if d == "say":
            out.append(f"{ind}IEMessageSetup({_int(s.get('actor'))});")
            if s.get("block"):
                out.append(f"{ind}IEChangeBlock({_str(s['block'])});")
            out += [f"{ind}MessageLoop(-1);", f"{ind}MessageEnd();"]
        elif d == "ask":
            _ASK[0] += 1
            var = f"answer{_ASK[0]}"                       # one local per question (no redeclaration)
            out += [f"{ind}IEMessageSetup({_int(s.get('actor'))});", f"{ind}local {var} = MessageLoop(-1);",
                    f"{ind}if ({var} == 0) {{", f"{ind}    IEChangeBlock(\"【はいの場合】\");", f"{ind}    MessageLoop(-1);",
                    f"{ind}    MessageEnd();"]
            out += steps_code(s.get("yes", []), ind + "    ", battles)
            out += [f"{ind}}} else {{", f"{ind}    IEChangeBlock(\"【いいえの場合】\");", f"{ind}    MessageLoop(-1);",
                    f"{ind}    MessageEnd();"]
            out += steps_code(s.get("no", []), ind + "    ", battles)
            out.append(f"{ind}}}")
        elif d == "sound":
            out.append(f"{ind}PlaySE({_int(s.get('se'), 264)});")
        elif d == "music":
            out.append(f"{ind}PlayBGM({_int(s.get('bgm'), 7)}, 0);")
        elif d == "stop_music":
            out.append(f"{ind}StopBGM({_int(s.get('frames'), 20)});")
        elif d == "shake":
            sp, fr = _num(s.get('speed'), 5.0), _int(s.get('frames'), 20)
            out += [f"{ind}CameraShake({_num(s.get('power'), 0.3)}, {sp}, {fr});",
                    f"{ind}Camera2DShake({_num(s.get('power2d'), 4.0)}, {sp}, {fr});"]
        elif d == "flash":
            f = _int(s.get("frames"), 4)
            out += [f"{ind}StartFadeOut(true, {f}, 2);", f"{ind}WaitAllFade();", f"{ind}StartFadeIn(true, {f * 2 + 2}, 2);", f"{ind}WaitAllFade();"]
        elif d == "fade_out":
            f = _int(s.get("frames"), 15)
            out += [f"{ind}StartFadeOut(true, {f}, 1);", f"{ind}StartFadeOut(false, {f}, 1);", f"{ind}WaitAllFade();"]
        elif d == "fade_in":
            f = _int(s.get("frames"), 15)
            out += [f"{ind}StartFadeIn(true, {f}, 1);", f"{ind}StartFadeIn(false, {f}, 1);", f"{ind}WaitAllFade();"]
        elif d == "wait":
            out.append(f"{ind}WaitFrame({_int(s.get('frames'), 30)});")
        elif d == "zoom":
            out.append(f"{ind}CameraZoom({_int(s.get('zoom'), 28)}, {_int(s.get('frames'), 30)});")
        elif d == "screen_effect":
            out.append(f"{ind}ScreenEffectChange({_int(s.get('effect'), 2)}, {_int(s.get('frames'))});")
        elif d == "turn":
            w, t = _actor(s.get('who')), _actor(s.get('to'))
            out += [f"{ind}ActorTurnTarget({w}, {t});", f"{ind}Actor2DTurnTarget({w}, {t});"]
        elif d in ("show", "hide"):
            v = "true" if d == "show" else "false"
            a = _actor(s.get("actor"))
            out += [f"{ind}ActorSetVisible({a}, {v});", f"{ind}ActorSetCollide({a}, {v});", f"{ind}Actor2DSetCollide({a}, {v});",
                    f"{ind}ActorSetShadow({a}, {v});"]
        elif d == "set_flag":
            out.append(f"{ind}SetGlobalGameFlag({_int(s.get('flag'))}, {_int(s.get('value'), 1)});")
        elif d == "give_item":
            out.append(f"{ind}AutoAddItemInParty({_int(s.get('item'), 1)}, {_int(s.get('count'), 1)});")
        elif d == "battle":
            battles.append(s)
            out.append(f"{ind}LoadScenarioBattle({_int(s.get('scenario'), 304)});")
        elif d == "warp":
            out += [f"{ind}StartFadeOut(true, 15, 1);", f"{ind}StartFadeOut(false, 15, 1);", f"{ind}WaitAllFade();",
                    f"{ind}LoadField({_int(s.get('map'))}, {_int(s.get('locator'))}, 255);"]
        elif d == "if":
            op = s.get("op", "==") if s.get("op") in OPS else "=="
            out.append(f"{ind}if (GetGlobalGameFlag({_int(s.get('flag'))}) {op} {_int(s.get('value'))}) {{")
            out += steps_code(s.get("then", []), ind + "    ", battles)
            if s.get("else"):
                out.append(f"{ind}}} else {{")
                out += steps_code(s.get("else", []), ind + "    ", battles)
            out.append(f"{ind}}}")
        elif d == "script":
            code = str(s.get("code") or "").strip()
            if code:
                out.append(f"{ind}{code if code.endswith((';', '}', '{')) else code + ';'}")
    return out


def generate(levels: list[dict]) -> dict[str, str]:
    """Function sources (name -> text, 4-space indented as table members) for the levels of one area."""
    fns: dict[str, str] = {}
    talk, step, begin, battle_end, exits = [], [], [], [], []
    battles_seen: set[int] = set()
    for lv in levels:
        mid, ev = lv["map_id"], lv["events"]
        hidden = {_int(c.get("actor")): cond_expr(c.get("visible_if")) for c in ev.get("conditions", []) if c.get("actor") is not None}
        for k, e in enumerate(ev.get("events", [])):
            name = f"LE_{mid}_{k}"
            battles: list[dict] = []
            body = steps_code(e.get("steps", []), " " * 8, battles)
            if (e.get("trigger") or {}).get("kind") == "enter":
                # started from OnBeginScene while the level is still faded out: fade in first, or the screen stays
                # black (emulator-proven)
                body = ["        StartFadeIn(true, 15, 1);", "        StartFadeIn(false, 15, 1);", "        WaitAllFade();"] + body
            fns[name] = "\n".join([f"    function {name}() {{"] + body + ["    }"])
            for b in battles:
                row = _int(b.get("scenario"), 304)
                if row in battles_seen:
                    continue
                battles_seen.add(row)
                lines = [f"        if (battle_id == {row}) {{", "            if (GetBattleResult() != 2) {"]
                if b.get("win_flag"):
                    lines.append(f"                SetGlobalGameFlag({_int(b['win_flag'])}, {_int(b.get('win_value'), 1)});")
                lines += ["            } else {", "                local half = IsHalfGoldScenarioBattle(battle_id);",
                          "                DefaultBattleLoseRespawn(half);", "            }", "            return true;", "        }"]
                battle_end += lines
            t = e.get("trigger") or {}
            gate = cond_expr(e.get("only_if"))
            if t.get("kind") == "talk":
                a = _int(t.get("actor"))
                vis = hidden.get(a, "true")
                talk += [f"            if (map_id == {mid} && rc_id == {a}) {{",
                         f"                if (({vis}) && ({gate})) {{", f"                    StartEvent({name});",
                         "                } else {", "                    CatchEvent();", "                }",
                         "                return true;", "            }"]
            elif t.get("kind") == "step_on":
                step += [f"        if (here == {mid} && map_id == {_int(t.get('map'))} && locator == {_int(t.get('locator'))}) {{",
                         "            CatchEvent();", f"            if ({gate}) {{", f"                StartEvent({name});",
                         "            }", "            return true;", "        }"]
            elif t.get("kind") == "enter":
                begin.append((mid, gate, name))
        # hidden characters that nobody's event handles still must not talk
        handled = {_int((e.get("trigger") or {}).get("actor")) for e in ev.get("events", []) if (e.get("trigger") or {}).get("kind") == "talk"}
        for a, vis in hidden.items():
            if a not in handled:
                talk += [f"            if (map_id == {mid} && rc_id == {a} && !({vis})) {{", "                CatchEvent();",
                         "                return true;", "            }"]
        for x in ev.get("exits", []):
            exits += [f"        if (here == {mid} && map_id == {_int(x.get('map'))} && locator == {_int(x.get('locator'))} && !({cond_expr(x.get('works_if'))})) {{",
                      "            CatchEvent();", "            return true;", "        }"]

    # OnBeginScene: visibility rules, then the first matching "enter" event
    lines = ["    function LE_OnBeginScene() {", "        local map_id = GetLevelMapID();"]
    for lv in levels:
        mid, ev = lv["map_id"], lv["events"]
        conds = [c for c in ev.get("conditions", []) if c.get("actor") is not None]
        enters = [b for b in begin if b[0] == mid]
        if not conds and not enters:
            continue
        lines.append(f"        if (map_id == {mid}) {{")
        for c in conds:
            a = _actor(c.get("actor"))
            lines += [f"            if (!({cond_expr(c.get('visible_if'))})) {{", f"                ActorSetVisible({a}, false);",
                      f"                ActorSetCollide({a}, false);", f"                Actor2DSetCollide({a}, false);",
                      f"                ActorSetShadow({a}, false);"]
            if c.get("hide_locator") is not None:
                lines.append(f"                ActorWarpToMapJumpLocatorID({a}, {_int(c['hide_locator'])});")
            lines.append("            }")
        for n, (_m, gate, name) in enumerate(enters):
            lines += [f"            {'if' if n == 0 else 'else if'} ({gate}) {{", f"                StartEvent({name});", "            }"]
        lines.append("        }")
    lines.append("    }")
    fns["LE_OnBeginScene"] = "\n".join(lines)
    fns["LE_TrgRCommand"] = "\n".join(
        ["    function LE_TrgRCommand(type) {", "        if (type == 10) {", "            local map_id = GetLevelMapID();",
         "            local target_id = GetTargetActorID();", "            local rc_id = GetActorRegionCharacterID(target_id);"]
        + talk + ["        }", "        return false;", "    }"])
    fns["LE_TrgMapJumpEvent"] = "\n".join(
        ["    function LE_TrgMapJumpEvent(map_id, locator) {", "        local here = GetLevelMapID();"] + step + exits
        + ["        return false;", "    }"])
    fns["LE_OnBattleEnd"] = "\n".join(
        ["    function LE_OnBattleEnd() {", "        local battle_id = GetScenarioBattleID();"] + battle_end
        + ["        return false;", "    }"])
    return fns


HOOK_CALL = {
    "OnBeginScene": "        LE_OnBeginScene();",
    "OnBattleEnd": "        if (LE_OnBattleEnd()) {\n            return;\n        }",
    "TrgRCommand": "        if (LE_TrgRCommand(type)) {\n            return;\n        }",
    "TrgMapJumpEvent": "        if (LE_TrgMapJumpEvent(map_id, locator)) {\n            return;\n        }",
}


def base_source(area: str) -> tuple[str, str]:
    e = EDITS / f"{area}.nut"
    if e.is_file():
        return e.read_text(encoding="utf-8"), str(e)
    p = RETAIL_NUT / area / "script.decompiled.nut"
    if not p.is_file():
        raise SystemExit(f"no decompiled script for area {area}")
    return p.read_text(encoding="utf-8"), str(p)


def splice(text: str, area: str, fns: dict[str, str]) -> str:
    # drop an earlier build's functions and hook calls (the base may be an event_edits copy that already has them)
    text = re.sub(r"\n    function LE_\w+\([^)]*\) \{\n.*?\n    \}(?=\n)", "", text, flags=re.S)
    for call in HOOK_CALL.values():
        text = text.replace("\n" + call, "")
    for hook in HOOKS:
        m = re.search(rf"\n    function {hook}\([^)]*\) \{{(\}})?\n", text)
        if m is None:
            # the area has no such entry point: add one that only calls ours
            body = HOOK_CALL[hook]
            add = f"    function {hook}{HOOK_SIG[hook]} {{\n{body}\n    }}\n"
            text = _insert_before_end(text, area, add)
            continue
        if m.group(1):                                     # one-line empty body "{}"
            head = m.group(0)[:-3].rstrip("{")
            text = text.replace(m.group(0), f"{head}{{\n{HOOK_CALL[hook]}\n    }}\n", 1)
        else:
            text = text[:m.end()] + HOOK_CALL[hook] + "\n" + text[m.end():]
    add = "\n".join(fns[k] for k in sorted(fns)) + "\n"
    return _insert_before_end(text, area, add)


def _insert_before_end(text: str, area: str, add: str) -> str:
    end = text.rfind("\n};")
    if end < 0:
        raise SystemExit(f"script/{area}: table end not found")
    return text[:end + 1] + add + text[end + 1:]


def build(level: str, mod: Path, stage: bool) -> dict:
    info = level_info(level, mod)
    area = info["area"]
    if not area:
        raise SystemExit(f"{level}: no area script found for area byte {info['area_byte']}")
    levels = area_levels(area, mod)
    if not any(lv["level"] == level for lv in levels):
        levels.append(dict(info, events=load(level)))
    text, base = base_source(area)
    fns = generate(levels)
    src = splice(text, area, fns)
    OUT.mkdir(parents=True, exist_ok=True)
    out = OUT / f"{area}.nut"
    out.write_text(src, encoding="utf-8")
    cmd = [sys.executable, str(ROOT / "tools" / "script_build.py"), "pack" if stage else "compile", str(out), "--area", area]
    if stage:
        cmd += ["--mod", str(mod)]
    else:
        cmd += ["-o", str(OUT / f"{area}.cnut")]
    r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if r.returncode:
        raise SystemExit(f"script_build failed for {area}:\n{(r.stdout + r.stderr)[-3000:]}")
    return {"level": level, "area": area, "map_id": info["map_id"], "levels": [lv["level"] for lv in levels],
            "events": sum(len(lv["events"].get("events", [])) for lv in levels), "source": str(out), "base": base,
            "staged": stage}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("cmd", choices=["show", "build", "preview", "steps", "areas"])
    ap.add_argument("level", nargs="?")
    ap.add_argument("--mod", type=Path, default=ROOT / "mod")
    ap.add_argument("--stage", action="store_true")
    a = ap.parse_args()
    if a.cmd == "steps":
        print(json.dumps({"steps": STEPS, "triggers": TRIGGERS, "ops": OPS}, ensure_ascii=False))
        return 0
    if a.cmd == "areas":
        print(json.dumps(area_table()))
        return 0
    if not a.level:
        raise SystemExit("give a level")
    if a.cmd == "show":
        info = level_info(a.level, a.mod)
        info["events"] = load(a.level)
        info["path"] = str(events_path(a.level))
        print(json.dumps(info, ensure_ascii=False))
    elif a.cmd == "preview":
        info = level_info(a.level, a.mod)
        levels = [lv for lv in area_levels(info["area"], a.mod) if lv["level"] != a.level] + [dict(info, events=load(a.level))]
        print("\n".join(generate(levels).values()))
    else:
        print(json.dumps(build(a.level, a.mod, a.stage), ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
