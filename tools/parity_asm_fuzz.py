#!/usr/bin/env python3
"""RP3h: generated assembler lines (what a user may type, beyond capstone's spelling) for the keystone parity.

    python tools/parity_asm_fuzz.py [--n 200000] [--seed 1]      # writes build/rp/asm/fuzz.tsv, then checks it

Same file format and check as tools/parity_asm_corpus.py. Developer tool; nothing is written outside build/rp/asm.
"""
from __future__ import annotations

import argparse
import random
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from tools import parity_asm_corpus as pc  # noqa: E402

CONDS = ["", "", "", "", "eq", "ne", "hs", "cs", "lo", "cc", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le", "al"]
REGS = [f"r{i}" for i in range(16)] + ["sp", "lr", "pc", "ip", "fp", "sl", "sb", "a1", "a4", "v1", "v8", "r16", "R3", "SP"]


def gen_arm(r: random.Random) -> str:
    def reg(lo_only: bool = False) -> str:
        if lo_only:
            return f"r{r.randrange(8)}"
        return r.choice(REGS[:16]) if r.random() < 0.85 else r.choice(REGS)

    def imm(big: bool = True) -> str:
        k = r.random()
        if k < 0.3:
            v = r.randrange(256)
        elif k < 0.5:
            v = r.randrange(256) << (2 * r.randrange(16))
            v &= 0xFFFFFFFF
        elif k < 0.6:
            v = -r.randrange(1, 300)
        elif k < 0.7:
            v = (~(r.randrange(256) << (2 * r.randrange(12)))) & 0xFFFFFFFF
        elif k < 0.8:
            v = r.randrange(0x10000)
        else:
            v = r.randrange(1 << 32) if big else r.randrange(4096)
        form = r.random()
        if form < 0.6:
            s = hex(v) if v >= 0 else "-" + hex(-v)
        elif form < 0.9:
            s = str(v)
        else:
            s = f"({v} + 0)"
        return ("#" if r.random() < 0.93 else "") + s

    def shift() -> str:
        k = r.choice(["lsl", "lsr", "asr", "ror", "rrx", "LSL"])
        if k == "rrx":
            return k
        if r.random() < 0.3:
            return f"{k} {reg()}"
        return f"{k} #{r.choice([0, 1, 2, 5, 16, 31, 32, 33, -1])}"

    def mem(allow_reg: bool = True, rng: int = 4096) -> str:
        base = reg()
        k = r.random()
        if k < 0.2:
            inner = f"[{base}]"
        elif k < 0.6:
            off = r.choice([0, 4, -4, 255, 256, -256, 4095, 4096, -4095, r.randrange(-rng, rng), 1020, 1024, 1022])
            inner = f"[{base}, #{'-0' if r.random() < 0.05 else off}]"
        elif allow_reg:
            sign = r.choice(["", "-", "+", ""])
            sh = f", {shift()}" if r.random() < 0.4 else ""
            inner = f"[{base}, {sign}{reg()}{sh}]"
        else:
            inner = f"[{base}]"
        wb = "!" if r.random() < 0.25 else ""
        if r.random() < 0.2:
            post = r.choice([f"#{r.randrange(-300, 300)}", f"-{reg()}", reg(), f"{reg()}, {shift()}", "#-0"])
            return f"[{base}], {post}"
        return inner + wb

    def rlist(core: bool = True) -> str:
        n = r.randrange(1, 6)
        regs = sorted(r.sample(range(16), n))
        parts = []
        for x in regs:
            parts.append(f"r{x}" if r.random() < 0.8 else {13: "sp", 14: "lr", 15: "pc"}.get(x, f"r{x}"))
        if r.random() < 0.2 and n >= 2:
            return "{" + f"r{regs[0]}-r{regs[-1]}" + "}"
        return "{" + ", ".join(parts) + "}"

    c = r.choice(CONDS)
    s = "s" if r.random() < 0.3 else ""
    fam = r.randrange(16)
    if fam < 4:
        op = r.choice(["and", "eor", "sub", "rsb", "add", "adc", "sbc", "rsc", "orr", "bic"])
        k = r.random()
        if k < 0.4:
            return f"{op}{s}{c} {reg()}, {reg()}, {imm()}"
        if k < 0.6:
            return f"{op}{s}{c} {reg()}, {reg()}, {reg()}"
        if k < 0.8:
            return f"{op}{s}{c} {reg()}, {reg()}, {reg()}, {shift()}"
        if k < 0.9:
            return f"{op}{s}{c} {reg()}, {imm()}"
        return f"{op}{s}{c} {reg()}, {reg()}, #{r.randrange(256)}, #{r.choice([0, 2, 4, 30, 31, 32])}"
    if fam == 4:
        op = r.choice(["mov", "mvn", "cmp", "cmn", "tst", "teq"])
        if op in ("cmp", "cmn", "tst", "teq"):
            s = "s" if r.random() < 0.05 else ""
        k = r.random()
        if k < 0.5:
            return f"{op}{s}{c} {reg()}, {imm()}"
        if k < 0.75:
            return f"{op}{s}{c} {reg()}, {reg()}"
        return f"{op}{s}{c} {reg()}, {reg()}, {shift()}"
    if fam == 5:
        op = r.choice(["lsl", "lsr", "asr", "ror", "rrx", "neg", "cpy", "movw", "movt"])
        if op == "rrx":
            return f"rrx{s}{c} {reg()}, {reg()}"
        if op in ("neg", "cpy"):
            return f"{op}{s}{c} {reg()}, {reg()}"
        if op in ("movw", "movt"):
            return f"{op}{c} {reg()}, {imm(False)}"
        if r.random() < 0.5:
            return f"{op}{s}{c} {reg()}, {reg()}, #{r.choice([0, 1, 7, 31, 32, 33])}"
        return f"{op}{s}{c} {reg()}, {reg()}" + (f", {reg()}" if r.random() < 0.7 else "")
    if fam == 6:
        op = r.choice(["ldr", "str", "ldrb", "strb", "ldrt", "strt", "ldrbt", "strbt"])
        if op == "ldr" and r.random() < 0.05:
            return f"ldr{c} {reg()}, ={hex(r.randrange(1 << 32))}"
        return f"{op}{c} {reg()}, {mem()}"
    if fam == 7:
        op = r.choice(["ldrh", "strh", "ldrsb", "ldrsh", "ldrd", "strd", "ldrht", "strht", "ldrsbt", "ldrsht"])
        if op in ("ldrd", "strd"):
            a = r.randrange(15)
            second = f"r{a + 1}, " if r.random() < 0.7 else (f"r{r.randrange(16)}, " if r.random() < 0.5 else "")
            return f"{op}{c} r{a}, {second}{mem(True, 300)}"
        return f"{op}{c} {reg()}, {mem(r.random() < 0.7, 300)}"
    if fam == 8:
        op = r.choice(["ldm", "stm", "ldmia", "stmdb", "ldmfd", "stmfd", "ldmib", "stmda", "ldmea", "stmed", "push", "pop"])
        if op in ("push", "pop"):
            return f"{op}{c} {rlist()}"
        base = reg() + ("!" if r.random() < 0.6 else "")
        return f"{op}{c} {base}, {rlist()}" + (" ^" if r.random() < 0.1 else "")
    if fam == 9:
        op = r.choice(["mul", "mla", "mls", "umull", "umlal", "smull", "smlal", "umaal", "smulbb", "smultb", "smlabt", "smulwb",
                       "smlawt", "smlalbb", "smuad", "smusdx", "smlad", "smlsld", "smmul", "smmlar", "smmls", "usad8", "usada8"])
        n = {"mul": r.choice([2, 3]), "smulbb": 3, "smultb": 3, "smulwb": 3, "smuad": 3, "smusdx": 3, "smmul": 3, "usad8": 3}.get(op, 4)
        if r.random() < 0.05:
            n = r.choice([2, 3, 4, 5])
        return f"{op}{s if op in ('mul', 'mla', 'umull', 'umlal', 'smull', 'smlal') else ''}{c} " + ", ".join(reg() for _ in range(n))
    if fam == 10:
        op = r.choice(["b", "bl", "blx", "bx", "blx", "bxj"])
        if op in ("bx", "bxj") or (op == "blx" and r.random() < 0.5):
            return f"{op}{c} {reg()}"
        if op == "blx":
            c = ""
        tgt = 0x300000 + r.choice([0, 8, -8, 4, 1, 2, 3, r.randrange(-(1 << 25), 1 << 25), r.randrange(1 << 32) - 0x300000])
        return f"{op}{c} #{hex(tgt & 0xFFFFFFFF)}"
    if fam == 11:
        op = r.choice(["clz", "rev", "rev16", "revsh", "rbit", "sxtb", "uxth", "sxtab", "uxtah", "uxtb16", "sel", "qadd", "qdsub",
                       "sadd16", "uqsub8", "shasx", "usax", "pkhbt", "pkhtb", "ssat", "usat", "ssat16", "usat16"])
        if op in ("ssat", "usat"):
            return f"{op}{c} {reg()}, #{r.randrange(-1, 34)}, {reg()}" + (f", {shift()}" if r.random() < 0.4 else "")
        if op in ("ssat16", "usat16"):
            return f"{op}{c} {reg()}, #{r.randrange(-1, 18)}, {reg()}"
        if op in ("pkhbt", "pkhtb"):
            return f"{op}{c} {reg()}, {reg()}, {reg()}" + (f", {shift()}" if r.random() < 0.6 else "")
        if op in ("sxtb", "uxth", "uxtb16"):
            return f"{op}{c} {reg()}, {reg()}" + (f", ror #{r.choice([0, 8, 16, 24, 4])}" if r.random() < 0.4 else "")
        if op in ("sxtab", "uxtah"):
            return f"{op}{c} {reg()}, {reg()}, {reg()}" + (f", ror #{r.choice([0, 8, 16, 24, 4])}" if r.random() < 0.4 else "")
        if op in ("clz", "rev", "rev16", "revsh", "rbit"):
            return f"{op}{c} {reg()}, {reg()}"
        return f"{op}{c} {reg()}, {reg()}, {reg()}"
    if fam == 12:
        op = r.choice(["mrs", "msr", "svc", "swi", "bkpt", "nop", "yield", "wfi", "sev", "cpsie", "cpsid", "setend", "pld", "swp", "swpb",
                       "ldrex", "strex", "ldrexd", "strexd", "clrex", "dmb", "bfc", "bfi", "sbfx", "ubfx", "hint", "dbg", "smc", "udf"])
        if op == "mrs":
            return f"mrs{c} {reg()}, {r.choice(['apsr', 'cpsr', 'spsr', 'fpscr'])}"
        if op == "msr":
            return f"msr{c} {r.choice(['cpsr_fc', 'cpsr_f', 'cpsr', 'spsr_x', 'apsr_nzcvq', 'apsr_g', 'apsr', 'cpsr_cc'])}, " + (reg() if r.random() < 0.5 else imm())
        if op in ("svc", "swi", "bkpt", "hint", "dbg", "smc", "udf"):
            return f"{op}{c} {imm(False)}"
        if op in ("cpsie", "cpsid"):
            return f"{op} {r.choice(['i', 'f', 'aif', 'if', 'x'])}" + (f", #{r.randrange(32)}" if r.random() < 0.3 else "")
        if op == "setend":
            return f"setend {r.choice(['be', 'le', 'xx'])}"
        if op == "pld":
            return f"pld {mem()}"
        if op in ("swp", "swpb"):
            return f"{op}{c} {reg()}, {reg()}, [{reg()}]"
        if op in ("ldrex", "ldrexd"):
            return f"{op}{c} r{r.randrange(15)}, " + (f"r{r.randrange(16)}, " if op == "ldrexd" and r.random() < 0.5 else "") + f"[{reg()}]"
        if op in ("strex", "strexd"):
            return f"{op}{c} {reg()}, r{r.randrange(15)}, " + (f"r{r.randrange(16)}, " if op == "strexd" and r.random() < 0.5 else "") + f"[{reg()}]"
        if op in ("clrex", "nop", "yield", "wfi", "sev"):
            return op + c
        if op == "dmb":
            return f"dmb {r.choice(['ish', 'sy', 'st', 'oshst', 'nsh', 'xx'])}"
        if op == "bfc":
            return f"bfc{c} {reg()}, #{r.randrange(-1, 33)}, #{r.randrange(0, 34)}"
        return f"{op}{c} {reg()}, {reg()}, #{r.randrange(-1, 33)}, #{r.randrange(0, 34)}"
    if fam == 13:
        op = r.choice(["mcr", "mrc", "mcr2", "mrc2", "mcrr", "mrrc", "cdp", "ldc", "stc", "ldcl", "stc2", "ldc2l"])
        cp = f"p{r.choice([0, 1, 6, 9, 10, 11, 14, 15, 16])}"
        cr = lambda: f"c{r.choice([0, 1, 7, 10, 13, 15, 16])}"  # noqa: E731
        c2 = "" if op.endswith("2") or op.endswith("2l") else c
        if op in ("mcr", "mrc", "mcr2", "mrc2"):
            rt = reg() if r.random() < 0.9 else "apsr_nzcv"
            return f"{op}{c2} {cp}, #{r.randrange(9)}, {rt}, {cr()}, {cr()}" + (f", #{r.randrange(9)}" if r.random() < 0.7 else "")
        if op in ("mcrr", "mrrc"):
            return f"{op}{c2} {cp}, #{r.randrange(17)}, {reg()}, {reg()}, {cr()}"
        if op == "cdp":
            return f"cdp{c2} {cp}, #{r.randrange(17)}, {cr()}, {cr()}, {cr()}" + (f", #{r.randrange(9)}" if r.random() < 0.7 else "")
        k = r.random()
        if k < 0.5:
            m = f"[{reg()}, #{r.choice([0, 4, -4, 1020, -1020, 1024, 6])}]" + ("!" if r.random() < 0.3 else "")
        elif k < 0.8:
            m = f"[{reg()}], #{r.choice([4, -8, 1020, 2])}"
        else:
            m = f"[{reg()}], {{{r.randrange(260)}}}"
        return f"{op}{c2} {cp}, {cr()}, {m}"
    if fam == 14:
        sz = r.choice([".f32", ".f64", ".f32", ".f64", "", ".f16", ".i32"])
        reg_s = lambda: f"s{r.randrange(32)}"  # noqa: E731
        reg_d = lambda: f"d{r.randrange(16) if r.random() < 0.95 else r.randrange(32)}"  # noqa: E731
        vr = reg_d if sz == ".f64" else reg_s
        op = r.choice(["vadd", "vsub", "vmul", "vnmul", "vdiv", "vmla", "vmls", "vnmla", "vnmls", "vabs", "vneg", "vsqrt", "vcmp", "vcmpe",
                       "vmov", "vcvt", "vldr", "vstr", "vldmia", "vstmdb", "vpush", "vpop", "vmrs", "vmsr"])
        if op in ("vadd", "vsub", "vmul", "vnmul", "vdiv", "vmla", "vmls", "vnmla", "vnmls"):
            return f"{op}{c}{sz} {vr()}, {vr()}" + (f", {vr()}" if r.random() < 0.85 else "")
        if op in ("vabs", "vneg", "vsqrt"):
            return f"{op}{c}{sz} {vr()}, {vr()}"
        if op in ("vcmp", "vcmpe"):
            return f"{op}{c}{sz} {vr()}, " + (vr() if r.random() < 0.7 else r.choice(["#0", "#0.0", "#1"]))
        if op == "vmov":
            k = r.random()
            if k < 0.2:
                return f"vmov{c} {reg_s()}, {reg()}"
            if k < 0.35:
                return f"vmov{c} {reg()}, {reg_s()}"
            if k < 0.5:
                return f"vmov{c} {reg_d()}, {reg()}, {reg()}"
            if k < 0.6:
                return f"vmov{c} {reg()}, {reg()}, {reg_d()}"
            if k < 0.7:
                a = r.randrange(31)
                return f"vmov{c} s{a}, s{a + 1 if r.random() < 0.8 else a}, {reg()}, {reg()}"
            if k < 0.8:
                return f"vmov{c}{sz} {vr()}, {vr()}"
            if k < 0.9:
                return f"vmov{c}{r.choice(['.f32', '.f64'])} {r.choice([reg_s(), reg_d()])}, #{r.choice(['1.0', '0.5', '-2.0', '31.0', '0.1', '1', '0.125', '1.5e+00', '0'])}"
            return f"vmov{c}.32 d{r.randrange(16)}[{r.randrange(3)}], {reg()}"
        if op == "vcvt":
            pair = r.choice([(".f32", ".s32"), (".f32", ".u32"), (".s32", ".f32"), (".u32", ".f64"), (".f64", ".f32"), (".f32", ".f64"),
                             (".f64", ".s32"), (".s32", ".f64"), (".f32", ".s16"), (".s16", ".f32")])
            rr = r.choice(["vcvt", "vcvt", "vcvtr"])
            d = reg_d() if pair[0] == ".f64" else reg_s()
            m = reg_d() if pair[1] == ".f64" else reg_s()
            if r.random() < 0.2:
                return f"{rr}{c}{pair[0]}{pair[1]} {d}, {d}, #{r.randrange(0, 34)}"
            return f"{rr}{c}{pair[0]}{pair[1]} {d}, {m}"
        if op in ("vldr", "vstr"):
            return f"{op}{c} {r.choice([reg_s(), reg_d()])}, [{reg()}, #{r.choice([0, 4, -4, 8, 1020, 1024, 6, -1020])}]"
        if op in ("vpush", "vpop"):
            a = r.randrange(16)
            return f"{op}{c} {{d{a}-d{min(15, a + r.randrange(3))}}}" if r.random() < 0.5 else f"{op}{c} {{s{a}-s{a + r.randrange(4)}}}"
        if op in ("vldmia", "vstmdb"):
            a = r.randrange(16)
            return f"{op}{c} {reg()}{'!' if r.random() < 0.7 else ''}, {{d{a}-d{min(15, a + r.randrange(3))}}}"
        if op == "vmrs":
            return f"vmrs{c} {r.choice([reg(), 'APSR_nzcv'])}, {r.choice(['fpscr', 'fpexc', 'fpsid', 'mvfr0', 'xx'])}"
        return f"vmsr{c} {r.choice(['fpscr', 'fpexc', 'fpsid'])}, {reg()}"
    # syntax noise on a simple instruction
    base = r.choice([f"add r1, r2, #{r.randrange(300)}", "mov r0, r1", "ldr r0, [r1, #4]", "push {r4, lr}", "bx lr", f"b #{hex(0x300000 + 4 * r.randrange(-50, 50))}"])
    k = r.random()
    if k < 0.3:
        return base.upper()
    if k < 0.6:
        return base.replace(" ", "  ").replace(",", " , ")
    if k < 0.8:
        return base.replace(", ", ",")
    return "  " + base + " "


def gen_thumb(r: random.Random) -> str:
    lo = lambda: f"r{r.randrange(8)}" if r.random() < 0.85 else r.choice(["r8", "r12", "sp", "lr", "pc", "ip"])  # noqa: E731
    s = "s" if r.random() < 0.7 else ""
    fam = r.randrange(9)
    if fam == 0:
        op = r.choice(["add", "sub"])
        k = r.random()
        if k < 0.4:
            return f"{op}{s} {lo()}, {lo()}, #{r.choice([0, 1, 7, 8, 255, 256, -1, -8, 4, 508, 512, 1020])}"
        if k < 0.6:
            return f"{op}{s} {lo()}, #{r.choice([0, 1, 7, 8, 255, 256, -1, 508, 512, 1020])}"
        if k < 0.8:
            return f"{op}{s} {lo()}, {lo()}, {lo()}"
        return f"{op}{s} {lo()}, {lo()}"
    if fam == 1:
        op = r.choice(["mov", "movs", "cmp", "cmn", "tst", "mvn", "neg", "rsb"])
        if op in ("mov", "movs", "cmp"):
            return f"{op} {lo()}, " + (lo() if r.random() < 0.5 else f"#{r.choice([0, 1, 255, 256, -1])}")
        if op == "rsb":
            return f"rsb{s} {lo()}, {lo()}, #{r.choice([0, 1])}"
        return f"{op}{s if op in ('mvn', 'neg') else ''} {lo()}, {lo()}"
    if fam == 2:
        op = r.choice(["and", "eor", "adc", "sbc", "orr", "bic", "mul", "lsl", "lsr", "asr", "ror"])
        k = r.random()
        if op in ("lsl", "lsr", "asr", "ror") and k < 0.5:
            return f"{op}{s} {lo()}, {lo()}, #{r.choice([0, 1, 31, 32, 33])}"
        if k < 0.75:
            return f"{op}{s} {lo()}, {lo()}, {lo()}"
        return f"{op}{s} {lo()}, {lo()}"
    if fam == 3:
        op = r.choice(["ldr", "str", "ldrb", "strb", "ldrh", "strh", "ldrsb", "ldrsh"])
        k = r.random()
        base = r.choice([lo(), lo(), "sp", "pc"])
        if k < 0.6:
            return f"{op} {lo()}, [{base}, #{r.choice([0, 1, 2, 4, 31, 62, 124, 128, 1020, 1024, -4, '-0'])}]"
        if k < 0.8:
            return f"{op} {lo()}, [{base}, {lo()}]"
        return f"{op} {lo()}, [{base}]"
    if fam == 4:
        op = r.choice(["push", "pop", "ldm", "stm", "ldmia"])
        n = r.randrange(1, 5)
        regs = sorted(r.sample(list(range(8)) + [8, 14, 15, 13], n))
        lst = "{" + ", ".join(f"r{x}" for x in regs) + "}"
        if op in ("push", "pop"):
            return f"{op} {lst}"
        return f"{op} r{r.randrange(8)}{'!' if r.random() < 0.6 else ''}, {lst}"
    if fam == 5:
        op = r.choice(["b", "bl", "blx", "beq", "bne", "bhi", "blt"])
        d = r.choice([0, 2, 4, 6, 252, 254, 256, 258, -254, -256, -258, -260, 2044, 2046, 2048, -2048, -2050, 1, 3, r.randrange(-5000, 5000)])
        return f"{op} #{hex(0x100100 + d)}"
    if fam == 6:
        op = r.choice(["bx", "blx", "svc", "bkpt", "nop", "yield", "sev", "cpsie", "setend", "rev", "rev16", "revsh", "sxtb", "sxth", "uxtb", "uxth", "hint", "adr"])
        if op in ("bx", "blx"):
            return f"{op} {lo()}"
        if op in ("svc", "bkpt", "hint"):
            return f"{op} #{r.choice([0, 1, 15, 16, 255, 256])}"
        if op in ("nop", "yield", "sev"):
            return op
        if op == "cpsie":
            return f"cpsie {r.choice(['i', 'f', 'aif'])}"
        if op == "setend":
            return f"setend {r.choice(['be', 'le'])}"
        if op == "adr":
            return f"adr {lo()}, #{hex(0x100100 + r.choice([0, 4, 8, 1020, 1024, -4, 2]))}"
        return f"{op} {lo()}, {lo()}"
    if fam == 7:
        return r.choice(["it eq", "cbz r0, #0x100110", "mov.w r0, r1", "add.w r0, r1, #1", "vadd.f32 s0, s1, s2", "mcr p15, #0, r0, c7, c10, #4",
                         "ldr r0, =0x1234", "orn r0, r1, r2", "movw r0, #1", "ldrd r0, r1, [r2]", "foo r0", "addeq r0, r1", "beq.n #0x100110"])
    return f"{r.choice(['adds', 'ADDS', 'movs'])}  {lo()},{lo()}"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--n", type=int, default=200_000)
    ap.add_argument("--seed", type=int, default=1)
    a = ap.parse_args()
    r = random.Random(a.seed)
    rows = []
    seen = set()
    while len(rows) < a.n:
        thumb = r.random() < 0.25
        line = gen_thumb(r) if thumb else gen_arm(r)
        addr = 0x00100100 if thumb else 0x00300000
        key = (thumb, line)
        if key in seen:
            continue
        seen.add(key)
        rows.append(("thumb" if thumb else "arm", addr, line))
    ks = pc.ks_bytes(rows)
    pc.OUT.mkdir(parents=True, exist_ok=True)
    path = pc.OUT / "fuzz.tsv"
    with path.open("w", encoding="utf-8", newline="\n") as f:
        for (mode, addr, text), b in zip(rows, ks):
            f.write(f"{mode}\t{addr:08X}\t{text}\t{b}\n")
    print(f"{len(rows):,} generated lines -> {path}")
    sys.argv = [sys.argv[0], "--reuse", "--check", "--corpus", str(path)]
    return pc.main()


if __name__ == "__main__":
    raise SystemExit(main())
