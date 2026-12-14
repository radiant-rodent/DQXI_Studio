#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""In-game probes for editor functions that had no emulator proof (2026-12-14 verification pass).

Every probe builds a throw-away mod under build/emu_test and writes its evidence to
out/emu/probe/<name>/ (never mod/, editor_projects/ or game_assets/).

    python -m tools.emu.editor_gaps_probe sheet_tile
        2D "Add tiles" (tools.map2d.apply_sheet_tiles): a magenta/cyan checker tile is drawn into a free
        slot of the Cobblestone church rgb sheet (every time-of-day sheet) and shown through a NEW chip on
        two aisle cells.  Result: the checker shows in the 2D church (field.png, coloured pixel count).
        NB: the editor's current Rust Save to mod does NOT call apply_sheet_tiles (see the verification
        report); this proves the tool/format, exactly like tools/emu/edit2d_probe.py does for tile chips.

    python -m tools.emu.editor_gaps_probe dialog_cond control|cond
        Dialogue Inspector "Appears when" (tools.npc_talk set-cond -> tools.text_tool.patch_conditions):
        character 182 (region 21) is restructured into two conversations, talk 0 (any time) "COND-A" and
        talk 1 (night only) "COND-B".  control: COND-A plays; cond: patch_conditions swaps the two
        time masks -> COND-B plays.  Checked in the live UI heap at the first message window.

    python -m tools.emu.editor_gaps_probe layout move|pane
        Layouts panel Save to mod (Rust `dqxi asset-replace replace --family layout ... --stage`, the same
        call the editor's AssetJob makes) on ui/common_3d win_talk_3d:
          move: the `win` pane is translated +110 px -> the talk window sits shifted to the right;
          pane: a copied pane `txt_probe` with the text "PANETEST 123" is added via
                tools.layout_tool.add_pane -> the text shows in the talk window (layout grows).

    python -m tools.emu.editor_gaps_probe kinds
        Add-menu donor kinds that had never been run (tools/emu/add_probe.py --kinds): Door, Double door,
        Gate, Trigger, Symbol (104-byte), Monster spawn point, Tockle spot.  Prints the probe names.
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools.emu import level_probe as P  # noqa: E402


def _out(name: str) -> Path:
    d = P.OUT / name
    d.mkdir(parents=True, exist_ok=True)
    return d


# ---------------------------------------------------------------------------------------------- sheet tile
def sheet_tile() -> int:
    from tools import map2d

    BG = "b011_105a"
    src_chp = (ROOT / "game_data" / "packs" / "2d" / "bg" / BG / f"{BG}.chp").read_bytes()
    src_bch = (ROOT / "game_data" / "packs" / "2d" / "bg" / BG / f"{BG}.bch").read_bytes()
    cm = map2d.ChipMap(src_chp)
    cols = cm.base_cols
    px = bytearray()
    for y in range(16):
        for x in range(16):
            px += bytes([255, 0, 255, 255]) if (x // 4 + y // 4) % 2 == 0 else bytes([0, 255, 255, 255])
    patched_bch, names = map2d.apply_sheet_tiles(src_bch, BG, [{"kind": "rgb", "col": 2, "row": 6, "size": 16, "rgba": px.hex()}])
    new_id = len(cm.chips)                      # appended after the retail chip table
    tiles = [{"index": 15 * cols + 17, "value": new_id}, {"index": 15 * cols + 18, "value": new_id}]
    patched_chp = map2d.apply_chp(src_chp, tiles, [[2, 6, 0, 0, 0]])
    name = f"gap_sheet_{int(time.time()) % 100000}"
    mod = P.build_mod_members(name, [(f"2d/bg/{BG}.pack", f"{BG}.chp", patched_chp),
                                     (f"2d/bg/{BG}.pack", f"{BG}.bch", patched_bch)])
    rep = P.run_probe(name, mod, attempts=2, save="user_citra_2d",
                      actions=[("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 1.0), ("B", 4, 1.0)])
    from PIL import Image
    img = Image.open(P.OUT / name / "field.png").convert("RGB").crop((0, 0, 400, 240))
    counts = {"magenta": 0, "cyan": 0}
    for y in range(img.size[1]):
        for x in range(img.size[0]):
            r, g, b = img.getpixel((x, y))
            if r > 180 and g < 90 and b > 180:
                counts["magenta"] += 1
            elif r < 90 and g > 180 and b > 180:
                counts["cyan"] += 1
    ok = bool(rep.get("ok")) and counts["magenta"] > 20 and counts["cyan"] > 20
    res = {"probe": name, "ok": ok, "crash": rep.get("crash"), "sheets": names,
           "pixels_top_screen": counts, "field": str(P.OUT / name / "field.png")}
    print(json.dumps(res, indent=1))
    return 0 if ok else 1


# ---------------------------------------------------------------------------------------------- dialog cond
def dialog_cond(mode: str) -> int:
    from tests.emu import runner as R
    from tools import npc_ie_edit, text_tool
    from tools.export_mod import stage_member

    REGION, CHAR = 21, 182
    NL = "\n"
    assert mode in ("control", "cond")
    name = f"gap_dcond2_{mode}_{int(time.time()) % 100000}"
    out = _out(name)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)

    def line(text, kind=0):
        return {"speaker": "", "text": text, "kind": kind, "b8": 0, "b9": 255, "b11": 0, "child_n": 0, "child": "", "tail": 0}

    def talk(text, time_mask):
        return {"group": 0, "min": 0, "time": time_mask, "first": 0, "redirect": 0x4000FFFF,
                "variants": [{"label": None, "lines": [line(text)]}]}

    model = {"talks": [talk("\u300cCOND-A\u3000\u3072\u3087\u3046\u3058\u300d", 15),
                       talk("\u300cCOND-B\u3000\u3072\u3087\u3046\u3058\u300d", 8)]}
    built = npc_ie_edit.apply(text_tool.rebuild_bank(npc_ie_edit.bank_path(REGION).read_bytes(), {}), {str(CHAR): model})
    if mode == "cond":
        built = text_tool.patch_conditions(built, [
            {"char": CHAR, "talk": 0, "group": 0, "min": 0, "time": 8, "first": 0},
            {"char": CHAR, "talk": 1, "group": 0, "min": 0, "time": 15, "first": 0},
        ])
    f = out / "npc_ie.bxon"
    f.write_bytes(built)
    stage_member(f"param/region/r{REGION:03d}.pack", "npc_ie.bxon", f, ws, work_dir=out / "staged")

    src = (ROOT / "game_assets" / "scripts" / "packs" / "script" / "b002" / "script.decompiled.nut").read_text(encoding="utf-8")
    a1 = "        local is_has_loveletter = GetItemNumInParty(2512) != 0;" + NL
    edited = src.replace(a1, "        local is_has_loveletter = true;" + NL, 1)
    f0 = "    function IE_Z_A_030_M02_0155_A030_F05() {" + NL
    f1 = "        BookIDMessageSetup(58);" + NL
    inner = NL.join(["        StartFadeInDefault();", "        WaitAllFade();", "        WaitFrame(180);",
                     f"        IEMessageSetup({CHAR});", "        MessageLoop(-1);", "        MessageEnd();", "        return;"]) + NL
    edited = edited.replace(f0 + f1, f0 + inner + f1, 1)
    nut = out / "b002_cond.nut"
    nut.write_text(edited, encoding="utf-8")
    proc = subprocess.run([sys.executable, "tools/script_build.py", "pack", str(nut), "--area", "b002", "--tier", "source", "--mod", str(ws)],
                          cwd=ROOT, capture_output=True, text=True, timeout=600)
    if proc.returncode:
        print(proc.stderr[-400:])
        return 1
    R.export(ws, out / "export", "bin")

    seen = []

    def hook(run, stage):
        if stage == "loaded":
            seen.append({"A": run.emu.find_utf16("COND-A", start=0x33000000, end=0x34000000),
                         "B": run.emu.find_utf16("COND-B", start=0x33000000, end=0x34000000)})

    rep = P.run_probe(name, out / "export" / "luma", attempts=2, save="user_heliodor",
                      actions=[("A", 3, 1.2)] * 6, hook=hook)
    want, other = ("A", "B") if mode == "control" else ("B", "A")
    live = seen[0] if seen else {}
    ok = bool(rep.get("ok")) and bool(live.get(want)) and not live.get(other)
    print(json.dumps({"probe": name, "ok": ok, "crash": rep.get("crash"), "live_ui_heap": live,
                      "field": str(out / "field.png")}, indent=1))
    return 0 if ok else 1


# ---------------------------------------------------------------------------------------------- layout
def layout(mode: str) -> int:
    from tests.emu import runner as R
    from tools import layout_tool
    from tools.emu import extras

    DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"
    ASSET = "arcs/ui/common_3d/common_3d/blyt/win_talk_3d.bflyt.json"
    assert mode in ("move", "pane", "frame")
    name = f"gap_layout_{mode}_{int(time.time()) % 100000}"
    out = _out(name)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
    d = json.loads((ROOT / "game_assets" / "layouts" / ASSET).read_text(encoding="utf-8"))
    if mode == "move":
        win = next(p for p in d["panes"] if p.get("name") == "win")
        win["translate"][0] += 110.0
        edited = d
    elif mode == "frame":
        # a copied pane without text: a second talk-window frame 120 px above the real one
        edited = layout_tool.add_pane(d, "win", "win_probe")
        pn = next(p for p in edited["panes"] if p.get("name") == "win_probe")
        pn["translate"] = [0.0, 98.0, 0.0]
        if os.environ.get("PANE_GROUPS"):
            edited = _join_groups(edited, "win", "win_probe")
    else:
        edited = layout_tool.add_pane(d, "txt1", "txt_probe")
        pn = next(p for p in edited["panes"] if p.get("name") == "txt_probe")
        # txt1 hangs under null_scroll_talk (y -35): y -80 / -98 are below the top screen. Same y as txt1, shifted
        # 200 px right, second line -> right of the short "faithful disciple?" line of the church greeting
        pn["text"] = "\nPANETEST 123"
        pn["translate"] = [214.0, -32.0, 0.0]
    ef = out / "edited_layout.json"
    ef.write_text(json.dumps(edited, ensure_ascii=False), encoding="utf-8")
    proc = subprocess.run([str(DQXI), "--root", str(ROOT), "asset-replace", "replace", "--family", "layout", "--asset", ASSET,
                           "--file", str(ef), "--stage", "--mod", str(ws), "--json"],
                          cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if proc.returncode:
        print((proc.stdout or "")[-600:], (proc.stderr or "")[-600:])
        return 1
    R.export(ws, out / "export", "bin")
    seen = []

    def hook(run, stage):
        if stage == "loaded":
            seen.append(run.emu.find_utf16("PANETEST 123", start=0x33000000, end=0x34000000))

    rep = P.run_probe(name, out / "export" / "luma", attempts=2, save="user_heliodor",
                      actions=[("A", 3, 1.2)] * 6, hook=hook)
    # move: the shifted talk window is judged on field.png (it sits ~110 px right of the retail position);
    # pane: the copied pane's text must be live in the UI heap at the first message window
    ok = bool(rep.get("ok")) and (mode != "pane" or bool(seen and seen[0]))
    res = {"probe": name, "ok": ok, "crash": rep.get("crash"), "field": str(out / "field.png"),
           "pane_text_live": bool(seen and seen[0]) if mode == "pane" else None,
           "rust_result": json.loads((proc.stdout or "{}").strip().splitlines()[-1]) if (proc.stdout or "").strip() else {}}
    res["rust_result"].pop("staged", None)
    print(json.dumps(res, indent=1))
    return 0 if ok else 1


def _join_groups(d: dict, source: str, new_name: str) -> dict:
    """Experiment: list `new_name` in every grp1 that lists `source` (grp1 payload: name[32], u16 count, u16 pad,
    then count x name[24])."""
    import struct as st
    d = dict(d)
    secs = [dict(x) for x in d["raw_sections"]]
    for x in secs:
        if x["magic"] != "grp1":
            continue
        b = bytearray(bytes.fromhex(x["payload_hex"]))
        n = st.unpack_from("<H", b, 32)[0]
        names = [bytes(b[36 + 24 * k:60 + 24 * k]).split(b"\0")[0].decode() for k in range(n)]
        if source in names:
            b += new_name.encode().ljust(24, b"\0")
            st.pack_into("<H", b, 32, n + 1)
            x["payload_hex"] = b.hex()
    d["raw_sections"] = secs
    return d


# ---------------------------------------------------------------------------------------------- kinds
def kinds() -> int:
    out = {}
    for k in ["Door@0,-3.2", "Double door@0,-3.2", "Gate@0,-3.2", "Trigger@0,-3.2",
              "Symbol (unknown 104-byte record)@0,-3.2", "Monster spawn point@0,-3.2", "Tockle spot@0,-3.2"]:
        p = subprocess.run([sys.executable, "-m", "tools.emu.add_probe", "--kinds", k], cwd=ROOT,
                           capture_output=True, text=True, timeout=420, encoding="utf-8", errors="replace")
        lines = [l for l in (p.stdout or "").splitlines() if l.startswith('{"name"')]
        out[k] = json.loads(lines[-1]) if lines else {"ok": False, "rc": p.returncode}
        print(k, "->", out[k], flush=True)
    return 0 if all(v.get("ok") for v in out.values()) else 1


def main(argv: list[str] | None = None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    if not argv:
        print(__doc__)
        return 2
    cmd, rest = argv[0], argv[1:]
    if cmd == "sheet_tile":
        return sheet_tile()
    if cmd == "dialog_cond":
        return dialog_cond(rest[0] if rest else "control")
    if cmd == "layout":
        return layout(rest[0] if rest else "move")
    if cmd == "kinds":
        return kinds()
    print(__doc__)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
