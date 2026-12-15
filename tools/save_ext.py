#!/usr/bin/env python3
"""Save extension: room in the save for thousands of new items and chests (docs/reference/NEW_IDS.md, "Save extension").

The save keeps two bit arrays per item row: "obtained" (party +0x4B30) and "forged" (party +0x5830), 2,880 bits each,
so only 5 rows fit after the game's 2,875. This patch moves both arrays into a part of the save no code uses
(party +0x4F18..+0x5418, file 0x8D18..0x9218: zero in every known save; the save copier Ui_DataPanel_CopyFromWork
copies it as part of its 0x640-byte block at +0x4DD8, whose first 0x140 bytes are the 40-entry spirit timer list):

    obtained  party +0x4F20, 0x200 bytes = 4,096 bits
    forged    party +0x5120, 0x200 bytes = 4,096 bits
    treasure  party +0x5320, 0xF8 bytes = 1,984 bits ("chest opened", one per fixed_drop_param row; retail 0x5418,
              100 bytes = 800 bits for 774 rows)

Pieces (all in code.bin, made on the active game version; nothing for the user to place):

* every code site that forms the old array address (an ``add X, Y, #hi`` ... ``add X, X, #lo`` pair, found by
  scanning the whole executable for pairs whose sum is the array offset) gets the new offset;
* the end of Ui_DataPanel_CopyFromWork (load and save both pass through it) branches to a stub that ORs any bits
  still in the old arrays into the new ones and clears the old ones. Old saves are converted on load this way, and a
  missed writer's bits are carried over the next time the game copies the save;
* the new-game resets that clear the old arrays (SaveData_ResetSaveWork, the forged reset at 0x1159DC) also clear
  the new area;
* the three loops that walk the whole "obtained" mask and fill fixed 2,880-bit arrays stay at 2,880 (table_extend
  CAPPED_SITES): new items are not counted in those totals (item list completion), which keeps them in bounds.

Stubs live at 0x7242D8.. (after Luma's LayeredFS payload area and the test input hook, before the kill guard),
0x724374 (after the kill guard) and 0x724F28 (after the English patch's 7-entry party-name table, which its code
never reads past; free in the retail executable too).

    python -m tools.save_ext check [code.bin]       # installed? sites ok? Luma / ARMv6K
"""
from __future__ import annotations

import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

BASE = 0x100000
PARTY_IN_OBJ = 0x24A98
OLD = {"obtained": 0x4B30, "forged": 0x5830, "treasure": 0x5418}
NEW = {"obtained": 0x4F20, "forged": 0x5120, "treasure": 0x5320}
TREASURE_CAPACITY = 0xF8 * 8         # fixed_drop_param rows the save can track
TREASURE_OLD_BITS = 800
EXT_START, EXT_SIZE = 0x4F18, 0x500
CAPACITY = 0x200 * 8                 # bits per array (item rows the save can track)
OLD_BITS = 2880

# (hi instruction, lo instruction, array, base): the pair forms party/obj + OLD[array]
SITES = [
    (0x18EA38, 0x18EA3C, "obtained", "party"),   # Item_PickRandomByCategory
    (0x1925C0, 0x1925C8, "obtained", "party"),   # Item_MarkOwnedVariants (writer)
    (0x2C3980, 0x2C3988, "obtained", "party"),   # maybe_Item_BuildCandidateListAlt
    (0x2C3A50, 0x2C3A58, "obtained", "party"),
    (0x35F41C, 0x35F420, "obtained", "party"),   # SaveData_RebuildPartyRoster (writer)
    (0x35F594, 0x35F598, "obtained", "party"),
    (0x5B0B3C, 0x5B0B40, "obtained", "obj"),     # Ui_ListWindow_MatchesFlagFilter
    (0x5B16EC, 0x5B1700, "obtained", "party"),   # Save_Senreki_* completion counters
    (0x5B1808, 0x5B181C, "obtained", "party"),
    (0x5B18A8, 0x5B18AC, "obtained", "party"),
    (0x5B1930, 0x5B1934, "obtained", "party"),
    (0x5B19A4, 0x5B19B8, "obtained", "party"),
    (0x5B1A98, 0x5B1A9C, "obtained", "party"),
    (0x5B1C08, 0x5B1C0C, "obtained", "party"),
    (0x5B1C90, 0x5B1C94, "obtained", "party"),
    (0x5B1D28, 0x5B1D2C, "obtained", "party"),
    (0x612AB8, 0x612AC0, "obtained", "party"),   # set "obtained" bit (no bound check; writer)
    (0x629E5C, 0x629E64, "obtained", "party"),   # Item_CountOwnedTypesFromBitmask
    (0x63BFC8, 0x63BFCC, "obtained", "party"),   # maybe_Item_GetNameColorTag
    (0x63C07C, 0x63C084, "obtained", "party"),   # Item_HasOwnedNameVariant
    (0x64CA70, 0x64CA80, "obtained", "party"),   # Item_ValidateAndCompactStorage
    (0x31400C, 0x314010, "forged", "party"),     # forge result (writer)
    (0x387D1C, 0x387D20, "forged", "party"),     # Ui_RecordWindow_CountByCategory
    (0x4F250C, 0x4F2510, "forged", "obj"),       # Ui_ChecklistWindow_RefreshRows
    (0x644238, 0x64423C, "forged", "obj"),       # maybe_Item_GetVariantOwnershipFlags
    (0x6125FC, 0x612604, "treasure", "party"),   # set "chest opened" bit (bound 0x6125F0)
    (0x66B3C0, 0x66B3C8, "treasure", "party"),   # test "chest opened" bit (bound 0x66B3B0)
]

COPY_EPILOGUE = 0x614910        # Ui_DataPanel_CopyFromWork: pop {r4-r8, sb, sl, pc}; r5 = destination
COPY_EPILOGUE_WORD = 0xE8BD87F0
RESET_SITES = [                 # (bl site, original target, array the call clears)
    (0x109A60, 0x116AE0, "obtained"),   # SaveData_ResetSaveWork: memclr(party+0x4B30, 0x168)
    (0x109AD0, 0x116AE0, "forged"),     # SaveData_ResetSaveWork: memclr(party+0x5830, 0x168)
    (0x1159DC, 0x116C10, "forged"),     # memcpy(party+0x5830, zeros, 0x168)
    (0x10F580, 0x116C10, "obtained"),   # SaveData_ResetAllSaveData: memcpy(party+0x4B30, zeros, 0x168)
]
CAVE = 0x7242D8
CAVE_END = 0x724360             # table_extend.KILL_GUARD
MEMCLR = 0x116AE0


def _imm_ok(v: int) -> bool:
    for rot in range(16):
        r = ((v << (2 * rot)) | (v >> (32 - 2 * rot))) & 0xFFFFFFFF
        if r < 256:
            return True
    return False


def _enc_imm(v: int) -> int:
    for rot in range(16):
        r = ((v << (2 * rot)) | (v >> (32 - 2 * rot))) & 0xFFFFFFFF
        if r < 256:
            return (rot << 8) | r
    raise ValueError(f"{v:#x} is not an ARM immediate")


def _dec_imm(w: int) -> int:
    rot, imm = (w >> 8) & 0xF, w & 0xFF
    return ((imm >> (2 * rot)) | (imm << (32 - 2 * rot))) & 0xFFFFFFFF


def split(value: int, hi_hint: int) -> tuple[int, int]:
    """hi + lo == value, both ARM immediates; prefers the hi of the original code."""
    cands = [hi_hint] + [value & ~((1 << s) - 1) for s in range(4, 20, 2)]
    for hi in cands:
        lo = value - hi
        if lo >= 0 and _imm_ok(hi) and _imm_ok(lo):
            return hi, lo
    for hi in range(value & ~0xFF, 0, -0x100):
        if _imm_ok(hi) and _imm_ok(value - hi):
            return hi, value - hi
    raise ValueError(f"cannot split {value:#x}")


def _word(code: bytes, a: int) -> int:
    return struct.unpack_from("<I", code, a - BASE)[0]


def _is_add_imm(w: int) -> bool:
    return (w & 0x0FE00000) == 0x02800000          # ADD (immediate), any condition, S=0


def _reads(code: bytes, a: int) -> set[int]:
    """Register numbers the instruction at ``a`` reads (capstone)."""
    import capstone

    md = capstone.Cs(capstone.CS_ARCH_ARM, capstone.CS_MODE_ARM)
    md.detail = True
    ins = next(md.disasm(code[a - BASE:a - BASE + 4], a))
    regs = ins.regs_access()[0]
    out = set()
    for r in regs:
        n = ins.reg_name(r)
        m = {"sb": 9, "sl": 10, "fp": 11, "ip": 12, "sp": 13, "lr": 14, "pc": 15}
        out.add(m[n] if n in m else int(n[1:]) if n.startswith("r") and n[1:].isdigit() else -1)
    return out


def _branch(at: int, target: int, link: bool, cond: int = 0xE) -> int:
    return (cond << 28) | ((0xB if link else 0xA) << 24) | (((target - (at + 8)) >> 2) & 0xFFFFFF)


CAVE_B = 0x724374              # 3 more free words after the kill guard (0x724360..0x724374)
CAVE_C = 0x724F28              # 28 free words (see the module doc)
CAVE_C_END = 0x724F98
MEMCPY = 0x116C10


def _asm(src: str, at: int) -> tuple[bytes, dict]:
    """Assemble ``src`` at ``at``; every non-label line is one ARM instruction, so labels are counted."""
    import keystone

    ks = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM)
    data = bytes(ks.asm(src, at)[0])
    lab, n = {}, 0
    for line in src.splitlines():
        t = line.strip()
        if not t:
            continue
        if t.endswith(":"):
            lab[t[:-1]] = at + 4 * n
        else:
            n += 1
    if 4 * n != len(data):
        raise ValueError("stub size does not match its instruction count")
    return data, lab


def _stub() -> tuple[list[tuple[int, bytes]], dict]:
    """The stubs as [(address, bytes)] and their entry points. Offsets are derived from the old array address the
    caller already holds, so each step is one instruction (all deltas are ARM immediates)."""
    d_obt = NEW["obtained"] - OLD["obtained"]            # +0x3F0
    d_frg = OLD["forged"] - NEW["forged"]                # 0x710 (subtracted)
    e_obt = EXT_START - OLD["obtained"]                  # +0x3E8
    e_frg = OLD["forged"] - EXT_START                    # 0x918 = 0x900 + 0x18
    hi_o, lo_o = split(OLD["obtained"], 0x4000)
    hi_f, lo_f = split(OLD["forged"], 0x5800)
    e1, e2 = split(e_frg, 0x900)
    src_a = f"""
    hook_copy:
        add r0, r5, #{hi_o:#x}
        add r0, r0, #{lo_o:#x}
        add r1, r0, #{d_obt:#x}
        bl move90
        add r1, r1, #{NEW["forged"] - NEW["obtained"] - OLD_BITS // 8:#x}
        add r0, r1, #{d_frg:#x}
        bl move90
        b {CAVE_C:#x}
        pop {{r4, r5, r6, r7, r8, sb, sl, pc}}
    move90:
        mov r2, #{OLD_BITS // 32}
    move_loop:
        ldr r3, [r0]
        ldr ip, [r1]
        orr ip, ip, r3
        str ip, [r1], #4
        mov r3, #0
        str r3, [r0], #4
        subs r2, r2, #1
        bne move_loop
        bx lr
    clr_obtained_memclr:
        push {{r0, lr}}
        bl {MEMCLR:#x}
    clr_obtained_after:
        pop {{r0, lr}}
        add r0, r0, #{e_obt:#x}
        b clr_tail
    clr_forged_memclr:
        push {{r0, lr}}
        bl {MEMCLR:#x}
        b clr_forged_after
    clr_forged_memcpy:
        push {{r0, lr}}
        bl {MEMCPY:#x}
    clr_forged_after:
        pop {{r0, lr}}
        sub r0, r0, #{e1:#x}
        sub r0, r0, #{e2:#x}
    clr_tail:
        mov r1, #{EXT_SIZE:#x}
        b {MEMCLR:#x}
    """
    data_a, lab = _asm(src_a, CAVE)
    src_b = f"""
    clr_obtained_memcpy:
        push {{r0, lr}}
        bl {MEMCPY:#x}
        b {lab['clr_obtained_after']:#x}
    """
    data_b, lab_b = _asm(src_b, CAVE_B)
    lab.update(lab_b)
    ht, lt = split(OLD["treasure"], 0x5400)
    hn, ln = split(NEW["treasure"], 0x5300)
    src_c = f"""
    move_treasure:
        add r0, r5, #{ht:#x}
        add r0, r0, #{lt:#x}
        add r1, r5, #{hn:#x}
        add r1, r1, #{ln:#x}
        mov r2, #{TREASURE_OLD_BITS // 32}
        bl {lab['move_loop']:#x}
        mov r0, r5
        pop {{r4, r5, r6, r7, r8, sb, sl, pc}}
    """
    data_c, lab_c = _asm(src_c, CAVE_C)
    lab.update(lab_c)
    return [(CAVE, data_a), (CAVE_B, data_b), (CAVE_C, data_c)], lab


def installed(code: bytes) -> bool:
    if _word(code, COPY_EPILOGUE) == COPY_EPILOGUE_WORD:
        return False
    if _word(code, 0x6125FC) == 0xE2800B15:               # add r0, r0, #0x5400: an item-only build of this patch
        raise ValueError("code.bin has an older save extension without chests; rebuild it from the version's code")
    return True


def install(code: bytes) -> tuple[bytes, list[str]]:
    """Return ``code`` with the save extension; refuses if any site is not the expected instruction."""
    out = bytearray(code)
    log = []
    if installed(code):
        return bytes(code), ["save extension already installed"]
    for hi_a, lo_a, arr, base in SITES:
        hw, lw = _word(code, hi_a), _word(code, lo_a)
        if not (_is_add_imm(hw) and _is_add_imm(lw)):
            raise ValueError(f"{hi_a:#x}/{lo_a:#x}: not an add-immediate pair")
        rd_hi, rd_lo, rn_lo = (hw >> 12) & 0xF, (lw >> 12) & 0xF, (lw >> 16) & 0xF
        if rd_hi != rd_lo or rn_lo != rd_lo:
            raise ValueError(f"{hi_a:#x}/{lo_a:#x}: registers do not chain")
        hi, lo = _dec_imm(hw & 0xFFF), _dec_imm(lw & 0xFFF)
        off = OLD[arr] + (PARTY_IN_OBJ if base == "obj" else 0)
        if hi + lo != off:
            raise ValueError(f"{hi_a:#x}/{lo_a:#x}: forms {hi + lo:#x}, expected {off:#x}")
        # nothing between the two may read X (the hi result must only feed the lo add)
        for a in range(hi_a + 4, lo_a, 4):
            if rd_lo in _reads(code, a):
                raise ValueError(f"{a:#x} reads r{rd_lo} between {hi_a:#x} and {lo_a:#x}")
        new_off = NEW[arr] + (PARTY_IN_OBJ if base == "obj" else 0)
        nhi, nlo = split(new_off, hi)
        struct.pack_into("<I", out, hi_a - BASE, (hw & ~0xFFF) | _enc_imm(nhi))
        struct.pack_into("<I", out, lo_a - BASE, (lw & ~0xFFF) | _enc_imm(nlo))
        log.append(f"{hi_a:#x} {arr} {base}+{off:#x} -> +{new_off:#x}")
    pieces, lab = _stub()
    limits = {CAVE: CAVE_END, CAVE_B: CAVE_B + 12, CAVE_C: CAVE_C_END}
    for at, data in pieces:
        if at + len(data) > limits[at]:
            raise ValueError(f"stub at {at:#x} is {len(data)} bytes, room {limits[at] - at}")
        if any(out[at - BASE:at - BASE + len(data)]):
            raise ValueError(f"the cave {at:#x} is not free")
        out[at - BASE:at - BASE + len(data)] = data
    struct.pack_into("<I", out, COPY_EPILOGUE - BASE, _branch(COPY_EPILOGUE, lab["hook_copy"], False))
    names = {("obtained", 0x116AE0): "clr_obtained_memclr", ("forged", 0x116AE0): "clr_forged_memclr",
             ("obtained", 0x116C10): "clr_obtained_memcpy", ("forged", 0x116C10): "clr_forged_memcpy"}
    for at, target, arr in RESET_SITES:
        if _word(code, at) != _branch(at, target, True):
            raise ValueError(f"{at:#x}: not bl {target:#x}")
        struct.pack_into("<I", out, at - BASE, _branch(at, lab[names[(arr, target)]], True))
    log.append(f"{len(SITES)} sites moved; stubs at {', '.join(f'{a:#x}+{len(d)}' for a, d in pieces)}; copy hook, "
               f"{len(RESET_SITES)} reset hooks")
    return bytes(out), log


def check(code: bytes) -> list[str]:
    from tools import luma_check

    problems = luma_check.check(code)
    from tools.check_armv6k import check_code
    arm = check_code(luma_check.RETAIL_CODE.read_bytes(), code)
    if not arm["ok"]:
        problems.append("ARMv7/VFPv3 instructions: " + ", ".join(f"{h['address']:#x}" for h in arm["hits"] if not h.get("data")))
    return problems


def main(argv: list[str]) -> int:
    if not argv or argv[0] != "check":
        print(__doc__)
        return 1
    from tools import code_edit
    code = Path(argv[1]).read_bytes() if len(argv) > 1 else code_edit.current_code()
    print("installed:", installed(code))
    if not installed(code):
        code = install(code)[0]
        print("(checked a copy with the extension installed)")
    problems = check(code)
    print("\n".join(problems) or "Luma and ARMv6K checks ok")
    return 1 if problems else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
