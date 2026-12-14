#!/usr/bin/env python3
"""RP3h: the assembler parity corpus. Every listing line `tools.code_edit show` prints for every function (retail and
every installed game version) plus syntax variants a user may type, each assembled by keystone at its address.

    python tools/parity_asm_corpus.py                 # writes build/rp/asm/corpus.tsv
    python tools/parity_asm_corpus.py --check         # also runs `dqxi asm-corpus` and compares

Lines: mode <TAB> address <TAB> text <TAB> keystone bytes (hex) or `!` + keystone's error text.
Address-independent lines are kept once (first address); branches and pc-relative lines keep every address.
Developer tool; nothing is written outside build/rp/asm.
"""
from __future__ import annotations

import argparse
import re
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
OUT = ROOT / "build" / "rp" / "asm"
DQXI = ROOT / "viewer_rs" / "target" / "release" / "dqxi.exe"

BRANCHY = re.compile(r"^(b|bl|blx|bx|cbz|cbnz)(eq|ne|hs|cs|lo|cc|mi|pl|vs|vc|hi|ls|ge|lt|gt|le|al)?(\.w|\.n)?$")


def address_bound(text: str) -> bool:
    mn, _, ops = text.partition(" ")
    return bool(BRANCHY.match(mn)) or "pc" in ops or mn.startswith("adr") or mn.startswith("ldr") and "#0x" in ops and "[" not in ops


def listing_lines() -> list[tuple[str, int, str]]:
    from tools import game_version as gv

    codes = [gv.RETAIL_CODE.read_bytes()]
    for name in gv.installed():
        p = gv.code_path(name)
        if p.is_file() and name != gv.ORIGINAL:
            codes.append(p.read_bytes())
    funcs = gv._functions()
    for c in gv.code_changes(gv.active()).get("caves", []) if gv.active() != gv.ORIGINAL else []:
        funcs.append({"address": c["address"], "size": c["size"], "mode": c.get("mode", "arm")})
    seen, out = set(), []
    for code in codes:
        for f in funcs:
            for line in gv.disasm_range(code, f["address"], max(f["size"], 4), f["mode"]):
                text = line[20:].strip() if len(line) > 20 else ""
                addr = int(line[:8], 16)
                if not text or text.startswith(".word"):
                    continue
                key = (f["mode"], text, addr if address_bound(text) else 0)
                if key in seen:
                    continue
                seen.add(key)
                out.append((f["mode"], addr, text))
    return out


def variants() -> list[tuple[str, int, str]]:
    """Hand-written syntax a user types that capstone never prints: aliases, other immediates, spacing, case."""
    arm = [
        "MOV R0, R1", "mov r0,r1", "mov r0, #1", "mov r0, #0x100", "mov r0, #-1", "mov r0, #0xffffff00", "mvn r0, #0",
        "mov r0, #257", "mov r0, #0x12345678", "add r0, r1, #-4", "sub r0, r1, #-4", "cmp r0, #-1", "cmn r0, #1",
        "and r0, r0, #0xffffff00", "bic r0, r0, #0xff", "add r0, r0, r1, lsl #2", "add r0, r0, r1, lsl r2", "add r0, r1",
        "adds r0, r1, r2", "addeq r0, r1, r2", "addseq r0, r1, r2", "addeqs r0, r1, r2", "movs pc, lr", "mov r0, r1, asr #32",
        "mov r0, r1, rrx", "mov r0, r1, ror #0", "lsl r0, r1, #2", "lsls r0, r1, r2", "asr r0, #3", "ror r0, r1, r2",
        "ldr r0, [r1]", "ldr r0, [r1, #4]", "ldr r0, [r1, #-4]", "ldr r0, [r1, #4]!", "ldr r0, [r1], #4", "ldr r0, [r1, r2]",
        "ldr r0, [r1, -r2]", "ldr r0, [r1, r2, lsl #2]", "ldr r0, [r1, r2, lsl #2]!", "ldr r0, [r1], -r2, asr #1",
        "ldrb r0, [r1, #0xfff]", "ldr r0, [r1, #4096]", "ldrh r0, [r1, #255]", "ldrh r0, [r1, #256]", "ldrsh r0, [r1, -r2]",
        "ldrsb r0, [r1], #-3", "ldrd r0, r1, [r2]", "ldrd r0, [r2, #8]", "strd r2, r3, [sp, #-8]!", "ldrex r0, [r1]",
        "strex r0, r2, [r1]", "ldrexb r0, [r1]", "strexd r0, r2, r3, [r1]", "ldrt r0, [r1], #4", "strbt r0, [r1]",
        "push {r4, lr}", "push {r4-r11, lr}", "pop {r4-r7, pc}", "push {r0}", "pop {r0}", "stmdb sp!, {r4, lr}",
        "ldmia sp!, {r4, pc}", "ldmfd sp!, {r0-r3}", "stmfd sp!, {r0-r3}", "ldm r0, {r1, r2}", "stmib r0!, {r1}",
        "ldmda r0, {r1, r2}^", "b #0x100000", "bl #0x100000", "blx #0x100002", "bx lr", "blx r3", "bxeq lr",
        "mul r0, r1, r2", "muls r0, r1, r2", "mla r0, r1, r2, r3", "umull r0, r1, r2, r3", "smlal r0, r1, r2, r3",
        "smulbb r0, r1, r2", "smlatb r0, r1, r2, r3", "smulwt r0, r1, r2", "smlalbt r0, r1, r2, r3", "smuad r0, r1, r2",
        "smmul r0, r1, r2", "smmlar r0, r1, r2, r3", "umaal r0, r1, r2, r3", "clz r0, r1", "rev r0, r1", "rev16 r0, r1",
        "revsh r0, r1", "sxtb r0, r1", "uxth r0, r1, ror #8", "sxtab r0, r1, r2", "uxtb16 r0, r1", "pkhbt r0, r1, r2, lsl #8",
        "pkhtb r0, r1, r2, asr #8", "ssat r0, #8, r1", "usat r0, #8, r1, lsl #4", "ssat16 r0, #8, r1", "sel r0, r1, r2",
        "qadd r0, r1, r2", "qdsub r0, r1, r2", "sadd16 r0, r1, r2", "uqsub8 r0, r1, r2", "shasx r0, r1, r2", "usad8 r0, r1, r2",
        "usada8 r0, r1, r2, r3", "mrs r0, apsr", "mrs r0, cpsr", "msr cpsr_fc, r0", "msr cpsr_f, #0xf0000000", "svc #0x32",
        "swi 0x32", "bkpt #1", "nop", "wfi", "yield", "sev", "cpsid i", "setend be", "pld [r0, #4]", "swp r0, r1, [r2]",
        "mcr p15, #0, r0, c7, c10, #4", "mrc p15, 0, r0, c13, c0, 3", "clrex", "dmb ish", "movw r0, #0x1234", "movt r0, #0x1234",
        "ubfx r0, r1, #4, #8", "bfi r0, r1, #4, #8", "bfc r0, #4, #8", "sdiv r0, r1, r2", "mls r0, r1, r2, r3", "rbit r0, r1",
        "vadd.f32 s0, s1, s2", "vadd.f64 d0, d1, d2", "vmul.f32 s0, s0, s1", "vmla.f32 s0, s1, s2", "vnmul.f64 d0, d1, d2",
        "vdiv.f32 s0, s1, s2", "vsqrt.f32 s0, s1", "vabs.f64 d0, d1", "vneg.f32 s3, s4", "vcmp.f32 s0, s1", "vcmpe.f32 s0, #0",
        "vcmp.f64 d0, #0", "vmrs APSR_nzcv, fpscr", "vmrs r0, fpscr", "vmsr fpscr, r0", "vmov s0, r0", "vmov r0, s0",
        "vmov d0, r0, r1", "vmov r0, r1, d0", "vmov s0, s1, r0, r1", "vmov.f32 s0, s1", "vmov.f64 d0, d1", "vmov.f32 s0, #1.0",
        "vmov.32 d0[1], r0", "vcvt.f32.s32 s0, s0", "vcvt.s32.f32 s0, s0", "vcvtr.s32.f32 s0, s1", "vcvt.f64.f32 d0, s0",
        "vcvt.f32.f64 s0, d0", "vcvt.f32.u32 s0, s1", "vcvt.f32.s32 s0, s0, #16", "vldr s0, [r0]", "vldr d0, [r0, #8]",
        "vldr s0, [r0, #-4]", "vstr s1, [sp, #0x3fc]", "vldmia r0!, {s0-s3}", "vstmdb sp!, {d8-d9}", "vpush {d8}", "vpop {s16-s17}",
        "vldr s0, [pc, #8]", "ldr r0, [pc, #8]", "ldr r0, [pc, #-8]", "adr r0, #0x100010", "add r0, pc, #8",
        "foo r0", "mov r0", "add r0, r1, #0x101", "ldr r0, [r1, #4097]", "", "mov r16, r0", "b", "push {}",
        "mov r0, r1 ; comment", "mov.w r0, r1", "ldr r0, =0x12345678", "movs r0, #1", "mov r0, #1 << 4",
    ]
    thumb = [
        "movs r0, #1", "mov r0, r1", "mov r8, r1", "adds r0, r1, r2", "adds r0, #200", "subs r0, r1, #3", "add r0, sp, #8",
        "add sp, #8", "sub sp, #0x1fc", "add r8, r9", "cmp r0, #255", "cmp r8, r1", "cmp r0, r1", "ands r0, r1", "eors r0, r1",
        "lsls r0, r1, #4", "lsrs r0, r1, #32", "asrs r0, r1", "rors r0, r1", "negs r0, r1", "muls r0, r1, r0", "mvns r0, r1",
        "tst r0, r1", "bics r0, r1", "orrs r0, r1", "adcs r0, r1", "sbcs r0, r1", "cmn r0, r1", "ldr r0, [r1, #124]",
        "ldr r0, [r1, #128]", "ldr r0, [sp, #1020]", "ldr r0, [r1, r2]", "ldrb r0, [r1, #31]", "ldrh r0, [r1, #62]",
        "ldrsb r0, [r1, r2]", "ldrsh r0, [r1, r2]", "str r0, [r1, #4]", "strb r0, [r1, r2]", "strh r0, [r1, #2]",
        "str r0, [sp, #4]", "ldr r0, [pc, #8]", "push {r4, lr}", "push {r4-r7, lr}", "pop {r4-r7, pc}", "pop {r0}",
        "ldm r0!, {r1, r2}", "stm r0!, {r1, r2}", "ldmia r0!, {r1}", "b #0x100100", "beq #0x100100", "bne #0x100000",
        "bl #0x100000", "blx #0x100000", "bx lr", "blx r3", "svc #1", "bkpt #0", "nop", "sxtb r0, r1", "uxth r0, r1",
        "rev r0, r1", "rev16 r0, r1", "revsh r0, r1", "cpsie i", "setend le", "adr r0, #0x100008", "mov r0, #1",
        "add r0, r1, #8", "add.w r0, r1, #0x100", "ldr.w r0, [r1, #0x400]", "movw r0, #0x1234", "it eq", "addeq r0, r1",
        "cbz r0, #0x100010", "foo", "mov r0, #300", "lsls r0, r1, #33",
    ]
    out = [("arm", 0x00300000, t) for t in arm] + [("thumb", 0x00100000 + 0x40, t) for t in thumb]
    # the branch and pc lines also at other addresses (sign / range of the offset)
    for t in ("b #0x100000", "bl #0x400000", "blx #0x700002", "beq #0x2FFFF8", "ldr r0, [pc, #-8]", "adr r0, #0x2FF000"):
        out.append(("arm", 0x00300000 + 0x1234, t))
    return out


WORKER = r"""
import sys, keystone
ks = {"arm": keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM),
      "thumb": keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_THUMB)}
for line in sys.stdin:
    mode, addr, text = line.rstrip("\n").split("\t", 2)
    try:
        enc, _ = ks[mode].asm(text, int(addr, 16))
        r = bytes(enc).hex() if enc else "!empty"
    except keystone.KsError as exc:
        r = "!" + str(exc)
    sys.stdout.write(r + "\n")
    sys.stdout.flush()
"""


def _run_chunk(rows: list[tuple[str, int, str]]) -> list[str]:
    """keystone in a child process; it corrupts its own memory now and then (access violation after many lines):
    restart after the last answered line, and a line that also crashes a fresh process answers `!crash`"""
    res: list[str] = []
    fresh = True
    while len(res) < len(rows):
        rest = rows[len(res):]
        payload = "".join(f"{m}\t{a:08X}\t{t}\n" for m, a, t in rest)
        r = subprocess.run([sys.executable, "-c", WORKER], input=payload, capture_output=True, text=True, encoding="utf-8")
        got = r.stdout.splitlines()
        res += got
        if r.returncode != 0 and len(res) < len(rows):
            if not got and fresh:
                res.append("!crash")
            fresh = not got
            continue
        fresh = True
    return res[:len(rows)]


def ks_bytes(rows: list[tuple[str, int, str]]) -> list[str]:
    from concurrent.futures import ThreadPoolExecutor

    n = 3000
    chunks = [rows[i:i + n] for i in range(0, len(rows), n)]
    with ThreadPoolExecutor(8) as ex:
        parts = list(ex.map(_run_chunk, chunks))
    return [x for p in parts for x in p]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--reuse", action="store_true", help="keep an existing corpus.tsv")
    ap.add_argument("--corpus", type=Path, help="check another corpus file (tools/parity_asm_fuzz.py)")
    a = ap.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    corpus = a.corpus or OUT / "corpus.tsv"
    if not (a.reuse and corpus.is_file()):
        t = time.perf_counter()
        rows = listing_lines() + variants()
        t1 = time.perf_counter()
        ks = ks_bytes(rows)
        t2 = time.perf_counter()
        with corpus.open("w", encoding="utf-8", newline="\n") as f:
            for (mode, addr, text), b in zip(rows, ks):
                f.write(f"{mode}\t{addr:08X}\t{text}\t{b}\n")
        print(f"{len(rows):,} lines (listing {t1 - t:.1f} s, keystone {t2 - t1:.1f} s) -> {corpus}")
    if a.check:
        out = corpus.with_name(corpus.stem + "_rust.tsv")
        t = time.perf_counter()
        subprocess.run([str(DQXI), "asm-corpus", str(corpus), str(out)], check=True)
        dt = time.perf_counter() - t
        exp = [l.split("	") for l in corpus.read_text(encoding="utf-8").splitlines()]
        got = [l.split("	") for l in out.read_text(encoding="utf-8").splitlines()]
        if len(exp) != len(got):
            print(f"line counts differ: {len(exp)} / {len(got)}")
            return 1
        import collections
        same = deliberate_enc = deliberate_ref = text_diff = 0
        bad = []
        for e, g in zip(exp, got):
            ke, rg = e[3], g[3]
            if rg.startswith("!3ds"):
                if ke.startswith("!"):
                    deliberate_ref += 1
                else:
                    deliberate_enc += 1
            elif ke == rg:
                same += 1
            elif ke.startswith("!") and rg.startswith("!"):
                same += 1
                text_diff += 1
            else:
                bad.append((e, g))
        by = collections.Counter((e[0], e[2].split(" ")[0]) for e, g in bad)
        print("worst:", by.most_common(30))
        shown = collections.Counter()
        for e, g in bad:
            k = (e[0], e[2].split(" ")[0])
            if shown[k] < 2:
                shown[k] += 1
                print("DIFF", e[0], e[1], e[2], "| keystone", e[3], "| rust", g[3])
            if sum(shown.values()) >= 60:
                break
        print(f"{same:,} / {len(exp):,} lines equal (bytes, or both refused; refusal texts differ on {text_diff:,}); "
              f"refused as not runnable on the 3DS: {deliberate_enc:,} keystone encodes, {deliberate_ref:,} keystone refuses too; "
              f"{len(bad):,} differ; rust {dt:.1f} s")
        return 1 if bad else 0
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
