"""Test-only: count how often the game evaluates curves of one motion file (field animation check).

    python -m tools.emu.curve_count_probe NAME MODDIR SECONDS MOTION.bch

Walks out of the Heliodor church (save user_heliodor), stops at the loading screen, finds MOTION.bch in RAM by a byte
signature, hooks Anim_Curve_Dispatch (0x65B890) and writes out/emu/probe/NAME/trace.json with the count and the callers.
0 = the clip does not play. See docs/agents/EDITOR_HANDOFF_2026-11-23.md.
"""
import json
import shutil
import struct
import sys
import time
from pathlib import Path

ROOT = Path(r".")
sys.path.insert(0, str(ROOT))
from keystone import Ks, KS_ARCH_ARM, KS_MODE_ARM  # noqa: E402

BASE = 0x100000
SITE = 0x177784
CAVE = 0x724100
TABLE = 0x839F80          # u32 index, 8 x u32 state pointers (unused here)
SITE2 = 0x5E7848          # actor state change (r0 actor, r1 new state)
CAVE2 = 0x724200
RING = 0x839F40           # u32 index, 23 x (actor, state)
NR = 15


SITE5 = 0x65B890        # Anim_Curve_Dispatch entry: r0 = curve struct (in the loaded motion file), lr = caller
CAVE5 = 0x724100
PRM = 0x839F40          # lo, hi, count, 8 unique lr


def patch(code: bytes) -> bytes:
    ks = Ks(KS_ARCH_ARM, KS_MODE_ARM)
    uniq = "".join(f"""
        ldr r3, [r1, #{0xC + 4 * i}]
        cmp r3, lr
        beq out
        cmp r3, #0
        streq lr, [r1, #{0xC + 4 * i}]
        beq out""" for i in range(8))
    asm = f"""
        push {{r1, r2, r3}}
        ldr r1, ={PRM:#x}
        ldr r2, [r1]
        cmp r0, r2
        blo out
        ldr r2, [r1, #4]
        cmp r0, r2
        bhs out
        ldr r2, [r1, #8]
        add r2, r2, #1
        str r2, [r1, #8]
        {uniq}
    out:
        pop {{r1, r2, r3}}
        push {{r4, lr}}
        b {SITE5 + 4:#x}
    """
    enc, _ = ks.asm(asm, CAVE5)
    out = bytearray(code)
    assert len(enc) <= 0x200, len(enc)
    assert not any(out[CAVE5 - BASE:CAVE5 - BASE + 0x200]), "cave used"
    assert out[SITE5 - BASE:SITE5 - BASE + 4] == bytes.fromhex("10402de9"), out[SITE5 - BASE:SITE5 - BASE + 4].hex()
    out[CAVE5 - BASE:CAVE5 - BASE + len(enc)] = bytes(enc)
    br, _ = ks.asm(f"b {CAVE5:#x}", SITE5)
    out[SITE5 - BASE:SITE5 - BASE + 4] = bytes(br)
    return bytes(out)


def main():
    from tests.emu import runner as R
    from tools.emu import stage_probe as M
    name, mod = sys.argv[1], Path(sys.argv[2])
    secs = float(sys.argv[3]) if len(sys.argv) > 3 else 8
    out = M.P.OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    code = out / "code_trace.bin"
    code.write_bytes(patch(R.build_test_code(textlog=True).read_bytes()))
    ws = R.workspace("probe_" + name, code, True)
    for f in (mod / "romfs").rglob("*"):
        if f.is_file():
            t = ws / "romfs" / f.relative_to(mod / "romfs")
            t.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(f, t)
    R.export(ws, out / "export", "bin")
    luma = out / "export" / "luma"
    extras, _ = R.load_emu_modules()
    samples = []
    with R.Run(extras, luma, save="user_heliodor", out=out) as run:
        ok, why = M.P._skip_to_title(run, 90)
        assert ok, why
        run.start_textlog()
        run.tap("A", settle=0.8)
        run.tap("A", settle=0.8)
        t1 = time.time()
        seen = False
        while time.time() - t1 < 40:
            st = M.screen_state(run)
            if st in ("recap", "talk"):
                run.tap("B", settle=0.35)
                seen |= st == "talk"
            elif st == "field" and (seen or time.time() - t1 > 12):
                break
            else:
                time.sleep(0.25)
        # out of the church door (the save stands inside it) and wait until the next level has loaded
        # walk out of the church door in short steps; stop at the first dark (loading) screen
        for _ in range(40):
            run.emu.walk("D", 0.25)
            if M.screen_state(run) != "field":
                break
        t_load = time.time()
        while time.time() - t_load < 20 and M.screen_state(run) != "field":
            time.sleep(0.25)
        time.sleep(2.0)
        rd = run.emu.rpc.read_memory
        bch = Path(sys.argv[4]).read_bytes()
        # a signature from the key data near the end of the file (pointers get relocated on load, key bytes do not)
        sig_off = None
        for off in range(len(bch) - 0x200, len(bch) // 2, -0x40):
            sg = bch[off:off + 48]
            if len(set(sg)) > 20 and bch.count(sg) == 1:
                sig_off = off
                break
        sig = bch[sig_off:sig_off + 48]
        t1 = time.time()
        base = None
        hits = []
        for lo in range(0x30000000, 0x38000000, 0x10000):
            try:
                buf = rd(lo, 0x10000 + 48)
            except Exception:
                continue
            i = buf.find(sig) if buf else -1
            if i >= 0:
                hits.append(hex(lo + i - sig_off))
                base = base or lo + i - sig_off
        samples.append({"scan_s": round(time.time() - t1, 1), "hits": hits, "size": len(bch)})
        # control: every curve evaluated anywhere in FCRAM
        run.emu.rpc.write_memory(PRM, struct.pack("<3I", 0x30000000, 0x38000000, 0) + bytes(32))
        time.sleep(1.0)
        w = struct.unpack("<11I", rd(PRM, 44))
        samples.append({"all_count": w[2], "all_callers": [hex(v) for v in w[3:] if v]})
        if base:
            run.emu.rpc.write_memory(PRM, struct.pack("<3I", base, base + len(bch), 0) + bytes(32))
            time.sleep(secs)
            w = struct.unpack("<11I", rd(PRM, 44))
            samples.append({"count": w[2], "callers": [hex(v) for v in w[3:] if v]})
    (out / "trace.json").write_text(json.dumps(samples, indent=1))
    print(out / "trace.json")


if __name__ == "__main__":
    main()
