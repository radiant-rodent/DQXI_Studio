//! Thumb-state encodings: the 16-bit Thumb-1 set (with the ARMv6 additions: cps, setend, rev, sxt/uxt, hints) and
//! BL / BLX. LLVM picks a 32-bit Thumb-2 encoding when no 16-bit one fits (`mov r0, #1` without `s`,
//! `ldr r0, [r1, #128]`, long branches); the ARM11 cannot run those, so they are refused.

use super::ops::{LReg, MemOff, Op, ShAmt, Shift};
use super::{AsmError, Mn, AR};

type E = AsmError;

fn wide(what: &str) -> AsmError {
    AsmError::NotOn3ds(format!("{what} needs a 32-bit Thumb-2 encoding"))
}

fn lo(o: Option<&Op>) -> Option<u16> {
    match o {
        Some(Op::Reg(r)) if *r < 8 => Some(*r as u16),
        _ => None,
    }
}

fn any_reg(o: Option<&Op>) -> AR<u16> {
    match o {
        Some(Op::Reg(r)) => Ok(*r as u16),
        _ => Err(E::Operand),
    }
}

fn imm(o: Option<&Op>) -> Option<i64> {
    match o {
        Some(Op::Imm { v, .. }) => Some(*v),
        _ => None,
    }
}

fn h(w: u16) -> AR<Vec<u8>> {
    Ok(w.to_le_bytes().to_vec())
}

fn reglist(o: Option<&Op>) -> AR<u32> {
    let Some(Op::List { regs, caret: false }) = o else { return Err(E::Operand) };
    let mut m = 0u32;
    for r in regs {
        match r {
            LReg::R(x) => m |= 1 << x,
            _ => return Err(E::Operand),
        }
    }
    Ok(m)
}

/// 32-bit BL / BLX (T1 / T2 encodings with J1 / J2).
fn bl(addr: u32, target: i64, x: bool) -> AR<Vec<u8>> {
    let pc = addr as i64 + 4;
    let base = if x { pc & !3 } else { pc };
    let off = (target as u32).wrapping_sub(base as u32) as i32 as i64;
    let o = off as u32;
    let s = (o >> 24) & 1;
    let i1 = (o >> 23) & 1;
    let i2 = (o >> 22) & 1;
    let j1 = (!(i1 ^ s)) & 1;
    let j2 = (!(i2 ^ s)) & 1;
    let imm10 = (o >> 12) & 0x3FF;
    let imm11 = (o >> 1) & 0x7FF;
    let hi = 0xF000 | s << 10 | imm10;
    let lo = if x { 0xC000 | j1 << 13 | j2 << 11 | (imm11 & 0x7FE) } else { 0xD000 | j1 << 13 | j2 << 11 | imm11 };
    let mut v = (hi as u16).to_le_bytes().to_vec();
    v.extend((lo as u16).to_le_bytes());
    Ok(v)
}

pub fn encode(mn: &Mn, ops: &[Op], addr: u32) -> AR<Vec<u8>> {
    // `movs` keeps its `s` in the split (LLVM): it is the flag-setting move
    let (b, s) = match mn.base.as_str() {
        "movs" => ("mov", true),
        x => (x, mn.s),
    };
    let wide_sfx = mn.has(".w");
    if wide_sfx {
        return Err(wide(&format!("{b}.w")));
    }
    if mn.suffixes.iter().any(|x| x != ".n") {
        if b.starts_with('v') {
            return Err(AsmError::NotOn3ds("VFP instructions cannot run in Thumb state on ARMv6K".into()));
        }
        return Err(E::Mnemonic);
    }
    // conditional execution outside branches needs an IT block (Thumb-2)
    let cond = mn.cond.filter(|c| *c != 14);
    if cond.is_some() && b != "b" {
        return Err(E::Empty);
    }
    let n = ops.len();
    match b {
        "b" => {
            let t = imm(ops.first()).ok_or(E::Operand)?;
            if n != 1 {
                return Err(E::Operand);
            }
            // LLVM checks target - addr (isSignedOffset<8|11, 1>), then the fixup (target - pc) is masked
            let v = (t as u32).wrapping_sub(addr) as i32 as i64;
            let off = v - 4;
            if v & 1 != 0 {
                return Err(wide("an odd branch target"));
            }
            match cond {
                Some(cc) => {
                    if !(-256..=254).contains(&v) {
                        return Err(wide("a conditional branch this far"));
                    }
                    h(0xD000 | (cc as u16) << 8 | ((off >> 1) as u16 & 0xFF))
                }
                None => {
                    if !(-2048..=2046).contains(&v) {
                        return Err(wide("a branch this far"));
                    }
                    h(0xE000 | ((off >> 1) as u16 & 0x7FF))
                }
            }
        }
        "bl" => {
            if s {
                return Err(E::Mnemonic);
            }
            let t = imm(ops.first()).ok_or(E::Operand)?;
            bl(addr, t, false)
        }
        "blx" => match ops {
            [Op::Reg(r)] => h(0x4780 | (*r as u16) << 3),
            [Op::Imm { v, .. }] => bl(addr, *v, true),
            _ => Err(E::Operand),
        },
        "bx" => match ops {
            [Op::Reg(r)] => h(0x4700 | (*r as u16) << 3),
            _ => Err(E::Operand),
        },
        "cbz" | "cbnz" | "it" | "ite" | "itt" | "itee" | "itet" | "itte" | "ittt" | "iteee" | "iteet" | "itete" | "itett" | "ittee" | "ittet" | "ittte" | "itttt" => {
            Err(AsmError::NotOn3ds(format!("{b} is a Thumb-2 instruction")))
        }
        "svc" | "swi" => {
            let v = imm(ops.first()).ok_or(E::Operand)?;
            if !(0..=255).contains(&v) || n != 1 {
                return Err(E::Operand);
            }
            h(0xDF00 | v as u16)
        }
        "bkpt" => {
            let v = if n == 0 { 0 } else { imm(ops.first()).ok_or(E::Operand)? };
            if !(0..=255).contains(&v) {
                return Err(E::Operand);
            }
            h(0xBE00 | v as u16)
        }
        "udf" => {
            let v = imm(ops.first()).ok_or(E::Operand)?;
            if !(0..=255).contains(&v) {
                return Err(wide("udf"));
            }
            h(0xDE00 | v as u16)
        }
        "hint" => {
            let v = imm(ops.first()).ok_or(E::Operand)?;
            if !(0..=15).contains(&v) || n != 1 {
                return Err(wide("hint"));
            }
            h(0xBF00 | (v as u16) << 4)
        }
        "nop" | "yield" | "wfe" | "wfi" | "sev" => {
            if n != 0 {
                return Err(E::Operand);
            }
            let k = ["nop", "yield", "wfe", "wfi", "sev"].iter().position(|x| *x == b).unwrap() as u16;
            h(0xBF00 | k << 4)
        }
        "cps" => {
            let im = mn.imod.ok_or(E::Operand)?;
            let Some(Op::Ident(f)) = ops.first() else { return Err(E::Operand) };
            if n != 1 {
                return Err(wide("cps with a mode"));
            }
            let mut a = 0u16;
            for ch in f.chars() {
                a |= match ch {
                    'a' => 4,
                    'i' => 2,
                    'f' => 1,
                    _ => return Err(E::Operand),
                };
            }
            h(0xB660 | ((im == 3) as u16) << 4 | a)
        }
        "setend" => match ops {
            [Op::Ident(e)] if e == "be" => h(0xB658),
            [Op::Ident(e)] if e == "le" => h(0xB650),
            _ => Err(E::Operand),
        },
        "rev" | "rev16" | "revsh" | "sxth" | "sxtb" | "uxth" | "uxtb" => {
            let (d, m) = (lo(ops.first()), lo(ops.get(1)));
            if n != 2 {
                if n == 3 && matches!(ops.get(2), Some(Op::Shift(Shift::Ror, Some(ShAmt::Imm(0))))) {
                    // ror #0 is the plain form
                } else {
                    return Err(if n == 3 { wide(b) } else { E::Operand });
                }
            }
            let (Some(d), Some(m)) = (d, m) else { return Err(wide(&format!("{b} with high registers"))) };
            let op = match b {
                "rev" => 0xBA00,
                "rev16" => 0xBA40,
                "revsh" => 0xBAC0,
                "sxth" => 0xB200,
                "sxtb" => 0xB240,
                "uxth" => 0xB280,
                _ => 0xB2C0,
            };
            h(op | m << 3 | d)
        }
        "push" | "pop" => {
            let m = reglist(ops.first())?;
            if n != 1 {
                return Err(E::Operand);
            }
            let extra = if b == "push" { 1 << 14 } else { 1 << 15 };
            if m & !(0xFF | extra) != 0 {
                return Err(wide(&format!("{b} with r8-r12 / sp")));
            }
            let base = if b == "push" { 0xB400 } else { 0xBC00 };
            h(base | (((m & extra) != 0) as u16) << 8 | (m & 0xFF) as u16)
        }
        "ldm" | "ldmia" | "ldmfd" | "stm" | "stmia" | "stmea" => {
            let load = b.starts_with("ldm");
            let (rn, wbk) = match ops.first() {
                Some(Op::Reg(r)) => (*r as u16, false),
                Some(Op::RegWb(r)) => (*r as u16, true),
                _ => return Err(E::Operand),
            };
            let m = reglist(ops.get(1))?;
            if n != 2 {
                return Err(E::Operand);
            }
            if rn >= 8 || m & !0xFF != 0 {
                return Err(wide(&format!("{b} with high registers")));
            }
            let in_list = m & (1 << rn) != 0;
            if load {
                // ldm Rn!, {...} when Rn is not in the list; ldm Rn, {...} when it is
                if wbk == in_list {
                    return Err(if wbk { E::Empty } else { wide("ldm without writeback") });
                }
            } else if !wbk {
                return Err(wide("stm without writeback"));
            }
            h(if load { 0xC800 } else { 0xC000 } | rn << 8 | m as u16)
        }
        "mov" | "movs" => {
            let d = any_reg(ops.first())?;
            match ops.get(1) {
                Some(Op::Imm { v, .. }) if n == 2 => {
                    if s && d < 8 && (0..=255).contains(v) {
                        h(0x2000 | d << 8 | *v as u16)
                    } else {
                        Err(wide("mov with this immediate"))
                    }
                }
                Some(Op::Reg(m)) if n == 2 => {
                    let m = *m as u16;
                    if s {
                        if d < 8 && m < 8 {
                            h(m << 3 | d)
                        } else {
                            Err(wide("movs with high registers"))
                        }
                    } else {
                        h(0x4600 | (d >> 3) << 7 | m << 3 | (d & 7))
                    }
                }
                Some(Op::Reg(m)) if n == 3 => {
                    // mov Rd, Rm, <shift> -> the shift instruction
                    let Some(Op::Shift(k, amt)) = ops.get(2) else { return Err(E::Operand) };
                    let name = match k {
                        Shift::Lsl => "lsl",
                        Shift::Lsr => "lsr",
                        Shift::Asr => "asr",
                        Shift::Ror => "ror",
                        Shift::Rrx => return Err(wide("rrx")),
                    };
                    let a = match amt {
                        Some(ShAmt::Imm(v)) => Op::Imm { v: *v, neg0: false, hash: true },
                        Some(ShAmt::Reg(r)) => Op::Reg(*r),
                        None => return Err(E::Operand),
                    };
                    encode(&Mn { base: name.into(), ..mn.clone() }, &[Op::Reg(d as u8), Op::Reg(*m), a], addr)
                }
                _ => Err(E::Operand),
            }
        }
        "lsl" | "lsr" | "asr" | "ror" => {
            let d = any_reg(ops.first())?;
            let (m, amt) = match n {
                2 => (d, ops.get(1)),
                3 => (any_reg(ops.get(1))?, ops.get(2)),
                _ => return Err(E::Operand),
            };
            if !s {
                return Err(wide(&format!("{b} without s")));
            }
            match amt {
                Some(Op::Imm { v, .. }) => {
                    if b == "ror" {
                        return Err(wide("ror by an immediate"));
                    }
                    let ok = if b == "lsl" { (0..=31).contains(v) } else { (1..=32).contains(v) };
                    if !ok {
                        return Err(E::Operand);
                    }
                    if d >= 8 || m >= 8 {
                        return Err(wide(&format!("{b} with high registers")));
                    }
                    let op = match b {
                        "lsl" => 0x0000,
                        "lsr" => 0x0800,
                        _ => 0x1000,
                    };
                    h(op | ((*v as u16) & 31) << 6 | m << 3 | d)
                }
                Some(Op::Reg(r)) => {
                    if d != m || d >= 8 || *r >= 8 {
                        return Err(wide(&format!("{b} with these registers")));
                    }
                    let op = match b {
                        "lsl" => 2,
                        "lsr" => 3,
                        "asr" => 4,
                        _ => 7,
                    };
                    h(0x4000 | op << 6 | (*r as u16) << 3 | d)
                }
                _ => Err(E::Operand),
            }
        }
        "add" | "sub" => addsub(mn, ops, addr),
        "adr" => Err(wide("adr")),
        "cmp" | "cmn" | "tst" => {
            if s {
                return Err(E::Mnemonic);
            }
            let rn = any_reg(ops.first())?;
            match ops.get(1) {
                Some(Op::Imm { v, .. }) if n == 2 && b == "cmp" => {
                    if rn < 8 && (0..=255).contains(v) {
                        h(0x2800 | rn << 8 | *v as u16)
                    } else {
                        Err(wide("cmp with this immediate"))
                    }
                }
                Some(Op::Reg(m)) if n == 2 => {
                    let m = *m as u16;
                    if rn < 8 && m < 8 {
                        let op = match b {
                            "tst" => 8,
                            "cmp" => 10,
                            _ => 11,
                        };
                        h(0x4000 | op << 6 | m << 3 | rn)
                    } else if b == "cmp" {
                        h(0x4500 | (rn >> 3) << 7 | m << 3 | (rn & 7))
                    } else {
                        Err(wide(&format!("{b} with high registers")))
                    }
                }
                _ => Err(wide(b)),
            }
        }
        "and" | "eor" | "adc" | "sbc" | "orr" | "bic" | "mvn" | "mul" | "neg" | "rsb" => {
            let op: u16 = match b {
                "and" => 0,
                "eor" => 1,
                "adc" => 5,
                "sbc" => 6,
                "rsb" | "neg" => 9,
                "orr" => 12,
                "mul" => 13,
                "bic" => 14,
                _ => 15,
            };
            if !s {
                return Err(wide(&format!("{b} without s")));
            }
            let d = any_reg(ops.first())?;
            let (x, y): (u16, u16) = match (b, n) {
                ("mvn" | "neg", 2) => (d, any_reg(ops.get(1))?),
                ("rsb", 3) => {
                    if imm(ops.get(2)) != Some(0) {
                        return Err(wide("rsb with a non-zero immediate"));
                    }
                    (d, any_reg(ops.get(1))?)
                }
                ("mul", 3) => {
                    let (rn, rm) = (any_reg(ops.get(1))?, any_reg(ops.get(2))?);
                    if rm == d {
                        (d, rn)
                    } else if rn == d {
                        (d, rm)
                    } else {
                        return Err(wide("muls with three different registers"));
                    }
                }
                (_, 2) => {
                    if let Some(Op::Imm { .. }) = ops.get(1) {
                        return Err(wide(&format!("{b} with an immediate")));
                    }
                    (d, any_reg(ops.get(1))?)
                }
                (_, 3) => {
                    let (rn, rm) = (any_reg(ops.get(1))?, ops.get(2));
                    let Some(Op::Reg(rm)) = rm else { return Err(wide(&format!("{b} with an immediate or shift"))) };
                    if rn == d {
                        (d, *rm as u16)
                    } else if *rm as u16 == d && matches!(b, "and" | "eor" | "adc" | "orr") {
                        (d, rn)
                    } else {
                        return Err(wide(&format!("{b} with three different registers")));
                    }
                }
                (_, 4) => return Err(wide(&format!("{b} with a shifted register"))),
                _ => return Err(E::Operand),
            };
            if x >= 8 || y >= 8 {
                return Err(wide(&format!("{b} with high registers")));
            }
            h(0x4000 | op << 6 | y << 3 | x)
        }
        "ldr" | "str" | "ldrb" | "strb" | "ldrh" | "strh" | "ldrsb" | "ldrsh" => ldst(mn, ops, addr),
        _ => {
            if b.starts_with('v') || b.starts_with('f') && b.len() > 4 {
                return Err(AsmError::NotOn3ds("VFP instructions cannot run in Thumb state on ARMv6K".into()));
            }
            // an instruction ARM state knows: in Thumb state it only exists as a Thumb-2 encoding
            match super::arm::encode(&Mn { cond: None, ..mn.clone() }, ops, addr) {
                Err(AsmError::Mnemonic) if !THUMB2_ONLY.contains(&b) => Err(E::Mnemonic),
                _ => Err(AsmError::NotOn3ds(format!("{b} is a Thumb-2 instruction in Thumb state"))),
            }
        }
    }
}

fn addsub(mn: &Mn, ops: &[Op], _addr: u32) -> AR<Vec<u8>> {
    let b = mn.base.as_str();
    let sub = b == "sub";
    let s = mn.s;
    let n = ops.len();
    let d = any_reg(ops.first())?;
    let (rn, third) = match n {
        2 => (d, ops.get(1)),
        3 => (any_reg(ops.get(1))?, ops.get(2)),
        _ => return Err(E::Operand),
    };
    match third {
        Some(Op::Imm { v, .. }) => {
            let v = *v;
            // sp / pc forms (no flags)
            if !s && rn == 13 && d == 13 {
                if v % 4 == 0 && (0..=508).contains(&v) {
                    return h(0xB000 | (sub as u16) << 7 | (v / 4) as u16);
                }
                if v < 0 && sub {
                    return Err(E::Operand);
                }
                if v % 4 == 0 && (-508..0).contains(&v) {
                    return h(0xB000 | (!sub as u16) << 7 | (-v / 4) as u16);
                }
                return Err(wide("add / sub sp with this immediate"));
            }
            if !s && !sub && rn == 13 && d < 8 {
                if v % 4 == 0 && (0..=1020).contains(&v) {
                    return h(0xA800 | d << 8 | (v / 4) as u16);
                }
                return Err(wide("add from sp with this immediate"));
            }
            if !s && !sub && rn == 15 && d < 8 {
                return Err(wide("add rd, pc, #imm encodes as Thumb-2 addw"));
            }
            if !s {
                return Err(wide(&format!("{b} without s")));
            }
            if d >= 8 || rn >= 8 {
                return Err(wide(&format!("{b}s with high registers")));
            }
            if v < 0 {
                return Err(wide(&format!("{b}s with a negative immediate")));
            }
            if d == rn && (n == 2 || v > 7) {
                if (0..=255).contains(&v) {
                    return h(0x3000 | (sub as u16) << 11 | d << 8 | v as u16);
                }
                return Err(wide(&format!("{b}s with this immediate")));
            }
            if (0..=7).contains(&v) {
                return h(0x1C00 | (sub as u16) << 9 | (v as u16) << 6 | rn << 3 | d);
            }
            Err(wide(&format!("{b}s with this immediate")))
        }
        Some(Op::Reg(m)) => {
            let m = *m as u16;
            if s {
                if n == 2 {
                    return Err(wide(&format!("{b}s with two registers")));
                }
                if d < 8 && rn < 8 && m < 8 {
                    return h(0x1800 | (sub as u16) << 9 | m << 6 | rn << 3 | d);
                }
                return Err(wide(&format!("{b}s with high registers")));
            }
            if !sub && (rn == d || m == d) {
                // add Rdn, Rm (no flags; any registers)
                let other = if rn == d { m } else { rn };
                return h(0x4400 | (d >> 3) << 7 | other << 3 | (d & 7));
            }
            Err(wide(&format!("{b} without s")))
        }
        Some(Op::Shift(..)) | None => Err(E::Operand),
        _ => Err(E::Operand),
    }
}

fn ldst(mn: &Mn, ops: &[Op], addr: u32) -> AR<Vec<u8>> {
    let b = mn.base.as_str();
    if mn.s {
        return Err(E::Mnemonic);
    }
    let rt = any_reg(ops.first())?;
    let Some(Op::Mem { base, off, wb, align: None }) = ops.get(1) else {
        if let (Some(Op::Imm { .. }), "ldr") = (ops.get(1), b) {
            let _ = addr;
            return Err(wide("ldr of a label"));
        }
        if let Some(Op::Lit(_)) = ops.get(1) {
            return Err(wide("ldr ="));
        }
        return Err(E::Operand);
    };
    if *wb || ops.len() > 2 {
        return Err(wide(&format!("{b} with writeback")));
    }
    let rn = *base as u16;
    if rt >= 8 {
        return Err(wide(&format!("{b} with a high register")));
    }
    match off {
        MemOff::Reg { neg: false, rm, shift: None } => {
            if rn >= 8 || *rm >= 8 {
                return Err(wide(&format!("{b} with high registers")));
            }
            let op = match b {
                "str" => 0,
                "strh" => 1,
                "strb" => 2,
                "ldrsb" => 3,
                "ldr" => 4,
                "ldrh" => 5,
                "ldrb" => 6,
                _ => 7,
            };
            h(0x5000 | op << 9 | (*rm as u16) << 6 | rn << 3 | rt)
        }
        MemOff::Reg { .. } => Err(wide(&format!("{b} with a shifted or negative index"))),
        MemOff::None | MemOff::Imm { .. } => {
            let (v, neg0) = match off {
                MemOff::Imm { v, neg0 } => (*v, *neg0),
                _ => (0, false),
            };
            if neg0 || v < 0 {
                return Err(wide(&format!("{b} with a negative offset")));
            }
            if b == "ldrsb" || b == "ldrsh" {
                return Err(wide(&format!("{b} with an immediate offset")));
            }
            if rn == 15 && b == "ldr" {
                if matches!(off, MemOff::None) {
                    return Err(wide("ldr [pc] without an offset"));
                }
                if v % 4 == 0 && v <= 1020 {
                    return h(0x4800 | rt << 8 | (v / 4) as u16);
                }
                return Err(wide("ldr pc-relative with this offset"));
            }
            if rn == 13 && (b == "ldr" || b == "str") {
                if v % 4 == 0 && v <= 1020 {
                    return h(if b == "ldr" { 0x9800 } else { 0x9000 } | rt << 8 | (v / 4) as u16);
                }
                return Err(wide(&format!("{b} sp-relative with this offset")));
            }
            if rn >= 8 {
                return Err(wide(&format!("{b} with a high base register")));
            }
            let (scale, op): (i64, u16) = match b {
                "str" => (4, 0x6000),
                "ldr" => (4, 0x6800),
                "strb" => (1, 0x7000),
                "ldrb" => (1, 0x7800),
                "strh" => (2, 0x8000),
                _ => (2, 0x8800),
            };
            if v % scale != 0 || v / scale > 31 {
                return Err(wide(&format!("{b} with this offset")));
            }
            h(op | ((v / scale) as u16) << 6 | rn << 3 | rt)
        }
    }
}

/// Thumb-2 mnemonics with no ARM-state twin.
const THUMB2_ONLY: [&str; 6] = ["orn", "tbb", "tbh", "addw", "subw", "pli"];
