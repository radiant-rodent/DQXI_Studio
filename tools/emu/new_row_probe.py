#!/usr/bin/env python3
"""Emulator proofs for NEW item and monster rows (tools/table_extend.py), save ``user_heliodor``.

    python -m tools.emu.new_row_probe item [--no-code]
    python -m tools.emu.new_row_probe monster --dungeon MOD_DIR --level LEVEL [--donor ROW] [--no-code]
    python -m tools.emu.new_row_probe items_ext [--no-ext] [--save-game] [--reload]

item:    item row 2875 "Proof herb" (copy of the Medicinal herb row 0) is the content of a chest imported into the
         Heliodor church next to the hero (fixed_drop_param row 12 -> item 2875). Walk right, press A: the game should
         say it found a Proof herb.
monster: a new monster row "Proofling" (copy of monster row ``--donor``, default 467) becomes the only monster of LEVEL in
         the mod MOD_DIR, whose church door must lead to LEVEL (e.g. made with tools/playtest_build.py). Walk out,
         wait for a symbol to start a battle, fight.
items_ext: 10 new item rows (2875..2884, past the retail save's 2,880-bit "obtained" mask, so the save extension
         tools/save_ext.py is installed); the church chest gives row 2884. RAM checks: the row's bit is set in the
         new array (party +0x4F20), the old array (+0x4B30) is empty after the load moved it, the retail bits arrived
         in the new array, and the sparkly-spot timers right after the old array (+0x4C98) are unchanged.
         --no-ext: same rows without the extension (control: the set-bit code writes into the timers).
--no-code builds the same data without the count patch (control).
--luma    boots the code.bin as Luma3DS leaves it on a real console (tools/luma_check.simulate: its LayeredFS
          payload area filled with undefined instructions, its path written), after checking it with luma_check.
"""
from __future__ import annotations

import json
import shutil
import struct
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from tools.emu import level_probe as P  # noqa: E402
from tools.emu import stage_probe as MC  # noqa: E402


def stage_item_chest(ws: Path, out: Path, item_row: int, drop_row: int | None = None) -> None:
    """A chest next to the hero in the Heliodor church. ``drop_row`` given: the chest uses that fixed_drop_param row
    as it is; else row 12 is set to ``item_row``."""
    from tools import level_records
    from tools.export_mod import stage_member

    donors = json.loads((ROOT / "game_assets" / "maps" / "donors.json").read_text(encoding="utf8"))["donors"]
    chest = next(d for d in donors if d["title"] == "Treasure chest")
    raw = (P.LEVELS / "b002_101a" / "level3d.bxon").read_bytes()
    ops = [{"op": "import", "donor": chest["level"], "offset": chest["object"]["record_offset"], "anchor": "0x152C",
            "shape": 100, "set": {"position": [1.3, 0.0, -3.5], "props": {"drop row": 12 if drop_row is None else drop_row}}}]
    level, _ = level_records.apply_ops(raw, ops)
    f = out / "work" / "church.bxon"
    f.write_bytes(level)
    stage_member("level3d/b002_101a.pack", "level3d.bxon", f, ws, work_dir=out / "staged")
    if drop_row is not None:
        return
    d = bytearray((ROOT / "game_data" / "packs" / "fieldcmn" / "fixed_drop_param.bxon").read_bytes())
    root = 0x24 + struct.unpack_from("<I", d, 0x24)[0]
    struct.pack_into("<HH", d, root + 12 * 8, item_row, 1)
    f = out / "work" / "fixed_drop_param.bxon"
    f.write_bytes(bytes(d))
    stage_member("fieldcmn.pack", "fixed_drop_param.bxon", f, ws, work_dir=out / "staged")


SAVE_PTR = 0x7BE320          # holds the game-data object; party/save block at +0x24A98 (code 0x20B0CC)
KILLS, OWNED = 0x3AE4, 0x4B30  # u32[1043] kill counters, then the 2,880-bit item "owned" mask


def peek_ext(emu) -> dict:
    """The old and new item bit arrays and the sparkly-spot timers after the old array."""
    obj = struct.unpack("<I", emu.read(SAVE_PTR, 4))[0]
    party = obj + 0x24A98
    old = emu.read(party + 0x4B30, 0x168)
    new = emu.read(party + 0x4F20, 0x200)
    timers = emu.read(party + 0x4C98, 0x20)
    bit = lambda arr, i: bool(arr[i >> 3] >> (i & 7) & 1)
    return {"old_bits": sum(bin(b).count("1") for b in old), "new_bits": sum(bin(b).count("1") for b in new),
            "new_2884": bit(new, 2884), "new_2875": bit(new, 2875), "old_word90_area_timers": timers.hex()}


def peek_chests(emu) -> dict:
    """The old and new "chest opened" bit arrays and the bytes after the old array."""
    obj = struct.unpack("<I", emu.read(SAVE_PTR, 4))[0]
    party = obj + 0x24A98
    old = emu.read(party + 0x5418, 100)
    new = emu.read(party + 0x5320, 0xF8)
    after = emu.read(party + 0x547C, 16)
    bit = lambda arr, i: bool(arr[i >> 3] >> (i & 7) & 1)
    out = {"old_bits": sum(bin(b).count("1") for b in old), "new_bits": sum(bin(b).count("1") for b in new),
           "new_813": bit(new, 813), "after_old_array": after.hex()}
    master = struct.unpack("<I", emu.read(0x7BE310, 4))[0]          # data master (code 0x11CB38)
    out["master"] = hex(master)
    if master:
        table = struct.unpack("<I", emu.read(master + 0x8FC, 4))[0]   # fixed_drop_param (code 0x63DCE8)
        out["drop_table"] = hex(table)
        if table:
            out["drop_rows"] = struct.unpack("<I", emu.read(table + 0x60, 4))[0]
            blob = struct.unpack("<I", emu.read(table + 0x58, 4))[0]
            data = blob + 0x24 + struct.unpack("<I", emu.read(blob + 0x24, 4))[0]
            out["drop_813"] = emu.read(data + 813 * 8, 8).hex()
    return out


def peek(emu) -> dict:
    """Kill counters (total and the donor row 467) and the first words of the item mask (where count[1043] would land)."""
    obj = struct.unpack("<I", emu.read(SAVE_PTR, 4))[0]
    party = obj + 0x24A98
    kills = struct.unpack("<1043I", emu.read(party + KILLS, 1043 * 4))
    mask = struct.unpack("<4I", emu.read(party + OWNED, 16))
    return {"obj": hex(obj), "kills_total": sum(kills), "kills_467": kills[467], "mask_words": [hex(x) for x in mask]}


PEEK_FN = [None]


def _patch_fast_run() -> list:
    """Let MC.fast_run understand a ("PEEK", 0, 0) action (reads RAM, no input)."""
    peeks = []

    import tests.emu.runner as R
    real_tap = R.Run.tap

    def tap(self, button, frames=2, settle=1.0):
        if button == "PEEK":
            try:
                peeks.append(PEEK_FN[0](self.emu))
            except Exception as e:  # noqa: BLE001
                peeks.append({"error": str(e)})
            return
        return real_tap(self, button, frames, settle)
    R.Run.tap = tap
    return peeks


def main() -> int:
    from tests.emu import runner as R
    from tools import table_extend as T

    kind = sys.argv[1]
    with_code = "--no-code" not in sys.argv
    name = f"new_{kind}" + ("" if with_code else "_nocode") + ("_luma" if "--luma" in sys.argv else "") + ("_noext" if "--no-ext" in sys.argv else "") + f"_{int(time.time()) % 100000}"
    out = P.OUT / name
    shutil.rmtree(out, ignore_errors=True)
    (out / "work").mkdir(parents=True)
    ws = R.workspace("probe_" + name, R.build_test_code(textlog=True), True)
    code = ws / "code" / "code.bin" if with_code else None
    PEEK_FN[0] = {"items_ext": peek_ext, "chests_ext": peek_chests}.get(kind, peek)
    if kind == "chests_ext":
        if "--mod" in sys.argv:
            # the fieldcmn.pack an editor run made (tools/table_extend.py editor chest ...): use its last row
            src = Path(sys.argv[sys.argv.index("--mod") + 1]).resolve()
            shutil.copytree(src / "romfs" / "fieldcmn.pack", ws / "romfs" / "fieldcmn.pack") if (src / "romfs" / "fieldcmn.pack").is_dir() else                 (ws / "romfs").mkdir(parents=True, exist_ok=True) or shutil.copyfile(src / "romfs" / "fieldcmn.pack", ws / "romfs" / "fieldcmn.pack")
            n = T.geometry(T._member(ws, "fieldcmn.pack", "fixed_drop_param.bxon"))[0]
            rows = [774, n - 1]
        else:
            rows = [T.add_chest(0xFFFF, 0, ws, None, work=out / "work", coins=0, gold=777)["chest_row"] if "--gold" in sys.argv else T.add_chest(0, 1, ws, None, work=out / "work")["chest_row"] for _ in range(40)]
        rep = {"rows": [rows[0], rows[-1]]}
        if with_code:
            from tools import save_ext
            c = code.read_bytes()
            c, log1 = T.patch_count(c, "chest", rows[-1] + 1)
            if "--no-ext" not in sys.argv:
                c, log2 = save_ext.install(c)
                rep["save_ext"] = log2[-1]
            code.write_bytes(c)
        stage_item_chest(ws, out, 0, drop_row=rows[-1])
        actions = ([("PEEK", 0, 0), ("B", 3, 1.0)] * 2 + [("WALK:R", 0.12, 0.5), ("A", 3, 0.3)] + [("WAIT", 0, 0.4)] * 6
                   + [("A", 3, 1.0), ("PEEK", 0, 0)]
                   # try to open it again: an opened chest gives nothing
                   + [("A", 3, 0.4)] + [("WAIT", 0, 0.4)] * 3 + [("B", 3, 0.6), ("PEEK", 0, 0)])
        if "--save-game" in sys.argv:
            actions += [("WALK:L", 0.12, 0.4), ("WALK:U", 0.35, 0.6)] + [("A", 3, 1.6)] * 14 + [("B", 3, 1.0)] * 4
        actions += [("START", 3, 1.5)]
    elif kind == "items_ext":
        rows = []
        for k in range(10):
            r = T.add_item(0, f"Proof herb {k + 1}", ws, None, work=out / "work")
            rows.append(r["item_row"])
        rep = {"rows": rows}
        if with_code:
            from tools import save_ext
            c = code.read_bytes()
            c, log1 = T.patch_count(c, "item", rows[-1] + 1)
            if "--no-ext" not in sys.argv:
                c, log2 = save_ext.install(c)
                rep["save_ext"] = log2[-1]
            code.write_bytes(c)
            rep["code_sites"] = len(log1)
        stage_item_chest(ws, out, rows[-1])
        actions = ([("PEEK", 0, 0), ("B", 3, 1.0)] * 2 + [("WALK:R", 0.12, 0.5), ("A", 3, 0.3)] + [("WAIT", 0, 0.4)] * 6
                   + [("A", 3, 1.0), ("PEEK", 0, 0)])
        if "--save-game" in sys.argv:
            # walk to the priest and confess (save): A through "Confession", "record?" Yes, slot, overwrite Yes
            actions += [("WALK:L", 0.12, 0.4), ("WALK:U", 0.35, 0.6)] + [("A", 3, 1.6)] * 14 + [("B", 3, 1.0)] * 4
        actions += [("START", 3, 1.5)]
    elif kind == "item":
        rep = T.add_item(0, "Proof herb", ws, code, work=out / "work")
        stage_item_chest(ws, out, rep["item_row"])
        actions = [("B", 3, 1.0)] * 2 + [("WALK:R", 0.12, 0.5), ("A", 3, 0.3)] + [("WAIT", 0, 0.4)] * 10 + [("A", 3, 1.0), ("START", 3, 1.5)]
    else:
        from tools import playtest_build

        arg = lambda k, d=None: sys.argv[sys.argv.index(k) + 1] if k in sys.argv else d  # noqa: E731
        if not arg("--dungeon") or not arg("--level"):
            raise SystemExit("monster needs --dungeon MOD_DIR (a mod whose church door leads to the level) and --level LEVEL")
        shutil.copytree(Path(arg("--dungeon")) / "romfs", ws / "romfs", dirs_exist_ok=True)
        rep = T.add_monster(int(arg("--donor", 467)), "Proofling", ws, code, work=out / "work")
        rep["encounters"] = playtest_build.only_monster(ws, arg("--level"), rep["monster_row"])
        actions = ([("PEEK", 0, 0), ("WALK:D", 1.5, 0.0)] * 2 + [("WAIT", 0, 4.0)]
                   + [("WALK:U", 1.0, 0.0), ("WAIT", 0, 0.8)] * 8
                   + [("A", 3, 1.5)] * 40 + [("WAIT", 0, 3.0)] * 2 + [("PEEK", 0, 0)])
    (out / "build.json").write_text(json.dumps(rep, indent=1, ensure_ascii=False), encoding="utf-8")
    R.export(ws, out / "export", "bin")
    if "--luma" in sys.argv:
        from tools import luma_check
        cb = out / "export" / "luma" / "titles" / "0004000000199200" / "code.bin"
        rep["luma_check"] = luma_check.check(cb.read_bytes())
        cb.write_bytes(luma_check.simulate(cb.read_bytes()))
        (out / "build.json").write_text(json.dumps(rep, indent=1, ensure_ascii=False), encoding="utf-8")
    peeks = _patch_fast_run()
    save = f"{kind}_saved" if "--reload" in sys.argv else "user_heliodor"
    if "--reload" in sys.argv:
        actions = [("PEEK", 0, 0), ("B", 3, 1.0), ("PEEK", 0, 0)]
    run = MC.fast_run(name, out / "export" / "luma", actions, save=save)
    if kind in ("items_ext", "chests_ext"):
        save_dir = ROOT / "third_party" / "emutest" / "azahar" / "user" / "sdmc" / "Nintendo 3DS" / ("0" * 32) / ("0" * 32) / "title" / "00040000" / "00199200" / "data" / "00000001"
        files = {}
        for f in sorted(save_dir.glob("Data*")):
            d = f.read_bytes()
            shutil.copyfile(f, out / f.name)
            if kind == "items_ext":
                new = 0x4F20 + 0x3E00          # file offset of the new "obtained" array
                files[f.name] = {"bit_2884": bool(d[new + 2884 // 8] >> (2884 % 8) & 1),
                                 "new_bits": sum(bin(b).count("1") for b in d[new:new + 0x200]),
                                 "old_bits": sum(bin(b).count("1") for b in d[0x8930:0x8930 + 0x168])}
            else:
                new = 0x5320 + 0x3E00
                files[f.name] = {"bit_813": bool(d[new + 813 // 8] >> (813 % 8) & 1),
                                 "new_bits": sum(bin(b).count("1") for b in d[new:new + 0xF8]),
                                 "old_bits": sum(bin(b).count("1") for b in d[0x9218:0x9218 + 100])}
        run["save_files"] = files
    run["peeks"] = peeks
    (out / "peeks.json").write_text(json.dumps(peeks, indent=1), encoding="utf-8")
    print(json.dumps({k: run.get(k) for k in ("name", "t", "crash", "error", "peeks", "save_files")}, indent=1))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
