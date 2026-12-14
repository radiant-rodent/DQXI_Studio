//! ARM-state encodings (ARMv6K + VFPv2, and the ARMv6T2 / VFPv3 ones `check_armv6k` names), following the operand
//! rules, aliases and validation of LLVM's ARM asm parser as keystone 0.9.2 ships it.

use super::ops::{LReg, MemOff, Op, ShAmt, Shift};
use super::{AsmError, Mn, AR};

type E = AsmError;

fn not3ds(why: &str) -> AsmError {
    AsmError::NotOn3ds(why.to_string())
}

/// LLVM `ARM_AM::getSOImmVal`: the 12-bit rotated-immediate encoding of `v`, if any.
pub fn so_imm(v: u32) -> Option<u32> {
    if v & !0xFF == 0 {
        return Some(v);
    }
    let rot = so_imm_rotate(v);
    if 0xFFFF_FF00u32.rotate_right(rot) & v != 0 {
        return None;
    }
    Some(v.rotate_left(rot) | ((rot >> 1) << 8))
}

fn so_imm_rotate(imm: u32) -> u32 {
    if imm & !0xFF == 0 {
        return 0;
    }
    let tz = imm.trailing_zeros();
    let rot = tz & !1;
    if imm.rotate_right(rot) & !0xFF == 0 {
        return (32 - rot) & 31;
    }
    if imm & 63 != 0 {
        let tz2 = (imm & !63).trailing_zeros();
        let rot2 = tz2 & !1;
        if imm.rotate_right(rot2) & !0xFF == 0 {
            return (32 - rot2) & 31;
        }
    }
    (32 - rot) & 31
}

/// A 32-bit immediate operand value (LLVM accepts -2^31 .. 2^32-1).
fn imm32(v: i64) -> AR<u32> {
    if v < i32::MIN as i64 || v > u32::MAX as i64 {
        return Err(E::Operand);
    }
    Ok(v as u32)
}

fn reg(o: Option<&Op>) -> AR<u32> {
    match o {
        Some(Op::Reg(r)) => Ok(*r as u32),
        _ => Err(E::Operand),
    }
}

fn nopc(r: u32) -> AR<u32> {
    if r == 15 {
        Err(E::Operand)
    } else {
        Ok(r)
    }
}

fn imm(o: Option<&Op>) -> AR<i64> {
    match o {
        Some(Op::Imm { v, .. }) => Ok(*v),
        _ => Err(E::Operand),
    }
}

/// `#imm` only (the `#` may be left out, as LLVM allows)
fn imm_range(o: Option<&Op>, lo: i64, hi: i64) -> AR<u32> {
    let v = imm(o)?;
    if v < lo || v > hi {
        return Err(E::Operand);
    }
    Ok(v as u32)
}

/// Shift-by-immediate field (imm5 << 7 | type << 5) with LLVM's range rules; `None` = no shift.
fn shift_imm(kind: Shift, amt: Option<ShAmt>) -> AR<u32> {
    match kind {
        Shift::Rrx => Ok(3 << 5),
        k => {
            let n = match amt {
                Some(ShAmt::Imm(n)) => n,
                _ => return Err(E::Operand),
            };
            let bad = n < 0 || (matches!(k, Shift::Lsl | Shift::Ror) && n > 31) || (matches!(k, Shift::Lsr | Shift::Asr) && n > 32);
            if bad {
                return Err(E::Operand);
            }
            if n == 0 {
                return Ok(0);
            }
            Ok(((n as u32 & 31) << 7) | (k.code() << 5))
        }
    }
}

/// Operand 2 of a data-processing instruction from `ops` (an immediate is returned separately).
enum Op2 {
    Imm(u32),
    Reg(u32),
    /// an explicit `#imm8, #rot` field
    Rot(u32),
}

fn op2(ops: &[Op]) -> AR<Op2> {
    match ops {
        [Op::Imm { v, .. }] => Ok(Op2::Imm(imm32(*v)?)),
        // `#imm8, #rot`: the rotation spelled out
        [Op::Imm { v, .. }, Op::Imm { v: rot, .. }] => {
            if !(0..=255).contains(v) || !(0..=30).contains(rot) || rot % 2 != 0 {
                return Err(E::Operand);
            }
            Ok(Op2::Rot((*v as u32) | ((*rot as u32) / 2) << 8))
        }
        [Op::Reg(m)] => Ok(Op2::Reg(*m as u32)),
        [Op::Reg(m), Op::Shift(k, amt)] => match amt {
            Some(ShAmt::Reg(s)) => Ok(Op2::Reg((*s as u32) << 8 | k.code() << 5 | 1 << 4 | *m as u32)),
            _ => Ok(Op2::Reg(shift_imm(*k, *amt)? | *m as u32)),
        },
        _ => Err(E::Operand),
    }
}

fn dp_opcode(base: &str) -> Option<u32> {
    Some(match base {
        "and" => 0,
        "eor" => 1,
        "sub" => 2,
        "rsb" => 3,
        "add" => 4,
        "adc" => 5,
        "sbc" => 6,
        "rsc" => 7,
        "tst" => 8,
        "teq" => 9,
        "cmp" => 10,
        "cmn" => 11,
        "orr" => 12,
        "mov" => 13,
        "bic" => 14,
        "mvn" => 15,
        _ => return None,
    })
}

/// A data-processing instruction; immediates that do not encode try LLVM's alias (mvn / sub / bic / cmn / sbc ...).
fn data_proc(mn: &Mn, op: u32, ops: &[Op]) -> AR<u32> {
    let c = mn.cc() << 28;
    let s = mn.s as u32;
    let (rd, rn, rest): (u32, u32, &[Op]) = match op {
        8..=11 => {
            if mn.s {
                return Err(E::Mnemonic);
            }
            (0, reg(ops.first())?, &ops[1..])
        }
        13 | 15 => (reg(ops.first())?, 0, &ops[1..]),
        _ => {
            let rd = reg(ops.first())?;
            match ops.get(1) {
                Some(Op::Reg(n)) if ops.len() >= 3 && !matches!(ops.get(2), Some(Op::Shift(..))) => (rd, *n as u32, &ops[2..]),
                _ => (rd, rd, &ops[1..]),
            }
        }
    };
    if rest.is_empty() {
        return Err(E::Operand);
    }
    let sbit = if (8..=11).contains(&op) { 1 } else { s };
    let enc = |op: u32, i: u32, o2: u32| c | i << 25 | op << 21 | sbit << 20 | rn << 16 | rd << 12 | o2;
    match op2(rest)? {
        Op2::Reg(o2) => {
            // register-shifted register: LLVM's GPRnopc operands for adc/sbc/rsc (Rd, Rn), compares (Rn), mov/mvn (Rd)
            if o2 & 0x10 != 0 {
                let bad = match op {
                    5 | 6 => rd == 15 || rn == 15,
                    8..=11 => rn == 15,
                    13 => rd == 15,
                    _ => false,
                };
                if bad {
                    return Err(E::Operand);
                }
            }
            Ok(enc(op, 0, o2))
        }
        Op2::Rot(f) => {
            if op == 4 && rn == 15 && !mn.s {
                let v = (f & 0xFF).rotate_right((f >> 8) * 2);
                return Ok(enc(op, 1, so_imm(v).ok_or(E::Operand)?));
            }
            Ok(enc(op, 1, f))
        }
        Op2::Imm(v) => {
            if let Some(e) = so_imm(v) {
                return Ok(enc(op, 1, e));
            }
            // the complementary instruction with ~v / -v
            let alt = match op {
                13 => Some((15, !v)),
                15 => Some((13, !v)),
                4 => Some((2, v.wrapping_neg())),
                0 => Some((14, !v)),
                14 => Some((0, !v)),
                10 => Some((11, v.wrapping_neg())),
                11 => Some((10, v.wrapping_neg())),
                _ => None,
            };
            if let Some((aop, av)) = alt
                && let Some(e) = so_imm(av) {
                    if matches!(op, 13 | 15) && (rd == 13 || rd == 15) || matches!(op, 10 | 11) && rn == 15 {
                        return Err(E::Operand);
                    }
                    if matches!(op, 10 | 11) && rn == 13 {
                        return Err(E::Feature);
                    }
                    return Ok(enc(aop, 1, e));
                }
            // `mov Rd, #imm16` is movw (ARMv6T2) in LLVM
            if op == 13 && !mn.s && v <= 0xFFFF {
                return Ok(c | 0x0300_0000 | (v >> 12) << 16 | rd << 12 | (v & 0xFFF));
            }
            Err(E::Operand)
        }
    }
}

/// `lsl Rd, Rm, #n` and friends: a `mov` with a shifted register.
fn shift_alias(mn: &Mn, kind: Shift, ops: &[Op]) -> AR<u32> {
    let c = mn.cc() << 28 | (mn.s as u32) << 20 | 0x01A0_0000;
    let rd = reg(ops.first())?;
    let (rm, amt) = match (kind, ops.len()) {
        (Shift::Rrx, 2) => (reg(ops.get(1))?, None),
        (Shift::Rrx, _) => return Err(E::Operand),
        (_, 2) => (rd, ops.get(1)),
        (_, 3) => (reg(ops.get(1))?, ops.get(2)),
        _ => return Err(E::Operand),
    };
    match amt {
        None => Ok(c | rd << 12 | 3 << 5 | rm),
        Some(Op::Reg(s)) => {
            if rd == 15 || rm == 15 || *s == 15 {
                return Err(E::Operand);
            }
            Ok(c | rd << 12 | (*s as u32) << 8 | kind.code() << 5 | 1 << 4 | rm)
        }
        Some(Op::Imm { v, .. }) => Ok(c | rd << 12 | shift_imm(kind, Some(ShAmt::Imm(*v)))? | rm),
        _ => Err(E::Operand),
    }
}

fn multiply(mn: &Mn, ops: &[Op]) -> AR<Option<u32>> {
    let c = mn.cc() << 28;
    let s = (mn.s as u32) << 20;
    let r = |i: usize| reg(ops.get(i)).and_then(nopc);
    let n = ops.len();
    let w = match mn.base.as_str() {
        "mul" => {
            let (rd, rn, rm) = match n {
                3 => (r(0)?, r(1)?, r(2)?),
                2 => (r(0)?, r(0)?, r(1)?),
                _ => return Err(E::Operand),
            };
            c | s | rd << 16 | rm << 8 | 0x90 | rn
        }
        "mla" | "mls" => {
            if n != 4 || (mn.base == "mls" && mn.s) {
                return Err(if mn.base == "mls" && mn.s { E::Mnemonic } else { E::Operand });
            }
            if mn.base == "mla" {
                c | 0x0020_0000 | s | r(0)? << 16 | r(3)? << 12 | r(2)? << 8 | 0x90 | r(1)?
            } else {
                let g = |i: usize| reg(ops.get(i));
                c | 0x0060_0000 | g(0)? << 16 | g(3)? << 12 | g(2)? << 8 | 0x90 | g(1)?
            }
        }
        "umull" | "umlal" | "smull" | "smlal" | "umaal" => {
            if n != 4 {
                return Err(E::Operand);
            }
            let op = match mn.base.as_str() {
                "umull" => 0x0080_0000,
                "umlal" => 0x00A0_0000,
                "smull" => 0x00C0_0000,
                "smlal" => 0x00E0_0000,
                _ => {
                    if mn.s {
                        return Err(E::Mnemonic);
                    }
                    0x0040_0000
                }
            };
            let g = |i: usize| reg(ops.get(i));
            c | op | if op == 0x0040_0000 { 0 } else { s } | g(1)? << 16 | g(0)? << 12 | g(3)? << 8 | 0x90 | g(2)?
        }
        b if b.len() == 6 && (b.starts_with("smla") || b.starts_with("smul")) && matches!(&b[4..], "bb" | "bt" | "tb" | "tt") => {
            let acc = b.starts_with("smla");
            let r = |i: usize| if acc && i != 3 { reg(ops.get(i)).and_then(nopc) } else { reg(ops.get(i)) };
            let xy = |ch: u8| -> AR<u32> {
                match ch {
                    b'b' => Ok(0),
                    b't' => Ok(1),
                    _ => Err(E::Mnemonic),
                }
            };
            let bb = b.as_bytes();
            let (x, y) = (xy(bb[4])?, xy(bb[5])?);
            if mn.s {
                return Err(E::Mnemonic);
            }
            if b.starts_with("smla") {
                if n != 4 {
                    return Err(E::Operand);
                }
                c | 0x0100_0000 | r(0)? << 16 | r(3)? << 12 | r(2)? << 8 | 0x80 | y << 6 | x << 5 | r(1)?
            } else {
                if n != 3 {
                    return Err(E::Operand);
                }
                c | 0x0160_0000 | r(0)? << 16 | r(2)? << 8 | 0x80 | y << 6 | x << 5 | r(1)?
            }
        }
        "smlawb" | "smlawt" | "smulwb" | "smulwt" => {
            let acc = mn.base.starts_with("smla");
            let r = |i: usize| if acc && i != 3 { reg(ops.get(i)).and_then(nopc) } else { reg(ops.get(i)) };
            let y = (mn.base.ends_with('t')) as u32;
            if mn.base.starts_with("smla") {
                if n != 4 {
                    return Err(E::Operand);
                }
                c | 0x0120_0000 | r(0)? << 16 | r(3)? << 12 | r(2)? << 8 | 0x80 | y << 6 | r(1)?
            } else {
                if n != 3 {
                    return Err(E::Operand);
                }
                c | 0x0120_0000 | r(0)? << 16 | r(2)? << 8 | 0xA0 | y << 6 | r(1)?
            }
        }
        "smlalbb" | "smlalbt" | "smlaltb" | "smlaltt" => {
            if n != 4 {
                return Err(E::Operand);
            }
            let bb = mn.base.as_bytes();
            let (x, y) = ((bb[5] == b't') as u32, (bb[6] == b't') as u32);
            c | 0x0140_0000 | r(1)? << 16 | r(0)? << 12 | r(3)? << 8 | 0x80 | y << 6 | x << 5 | r(2)?
        }
        "smuad" | "smuadx" | "smusd" | "smusdx" => {
            if n != 3 {
                return Err(E::Operand);
            }
            let sub = (mn.base.starts_with("smus") as u32) << 6;
            let x = (mn.base.ends_with('x') as u32) << 5;
            c | 0x0700_F010 | r(0)? << 16 | r(2)? << 8 | sub | x | r(1)?
        }
        "smlad" | "smladx" | "smlsd" | "smlsdx" => {
            if n != 4 {
                return Err(E::Operand);
            }
            let sub = (mn.base.starts_with("smls") as u32) << 6;
            let x = (mn.base.ends_with('x') as u32) << 5;
            let ra = reg(ops.get(3))?;
            c | 0x0700_0010 | r(0)? << 16 | ra << 12 | r(2)? << 8 | sub | x | r(1)?
        }
        "smlald" | "smlaldx" | "smlsld" | "smlsldx" => {
            if n != 4 {
                return Err(E::Operand);
            }
            let sub = (mn.base.starts_with("smls") as u32) << 6;
            let x = (mn.base.ends_with('x') as u32) << 5;
            c | 0x0740_0010 | r(1)? << 16 | r(0)? << 12 | r(3)? << 8 | sub | x | r(2)?
        }
        "smmul" | "smmulr" => {
            let r = |i: usize| reg(ops.get(i));
            if n != 3 {
                return Err(E::Operand);
            }
            c | 0x0750_F010 | r(0)? << 16 | r(2)? << 8 | (mn.base.ends_with('r') as u32) << 5 | r(1)?
        }
        "smmla" | "smmlar" | "smmls" | "smmlsr" => {
            let r = |i: usize| reg(ops.get(i));
            if n != 4 {
                return Err(E::Operand);
            }
            let sub = if mn.base.starts_with("smmls") { 0xC0 } else { 0 };
            c | 0x0750_0010 | r(0)? << 16 | r(3)? << 12 | r(2)? << 8 | sub | (mn.base.ends_with('r') as u32) << 5 | r(1)?
        }
        "usad8" => {
            let r = |i: usize| reg(ops.get(i));
            if n != 3 {
                return Err(E::Operand);
            }
            c | 0x0780_F010 | r(0)? << 16 | r(2)? << 8 | r(1)?
        }
        "usada8" => {
            let r = |i: usize| reg(ops.get(i));
            if n != 4 {
                return Err(E::Operand);
            }
            c | 0x0780_0010 | r(0)? << 16 | r(3)? << 12 | r(2)? << 8 | r(1)?
        }
        "sdiv" | "udiv" => return Err(E::Feature),
        _ => return Ok(None),
    };
    Ok(Some(w))
}

/// Load / store word and unsigned byte (addressing mode 2), with the T variants.
fn ldst(mn: &Mn, load: bool, byte: bool, user: bool, ops: &[Op], addr: u32) -> AR<Vec<u32>> {
    let c = mn.cc() << 28;
    let rt = reg(ops.first())?;
    let lb = (load as u32) << 20 | (byte as u32) << 22;
    match ops.get(1) {
        Some(Op::Lit(v)) if load && !user => {
            // `ldr Rt, =value`: a pc-relative load of the word that follows
            let v = imm32(*v)?;
            let _ = addr;
            Ok(vec![c | 0x0510_0000 | lb | 15 << 16 | rt << 12 | 4, v])
        }
        Some(Op::Mem { base, off, wb, align: None }) => {
            let rn = *base as u32;
            let post = ops.get(2);
            if let Some(p) = post {
                // post-indexed: [Rn], offset
                if *wb || *off != MemOff::None {
                    return Err(E::Operand);
                }
                let w = if user { 1 << 21 } else { 0 };
                let (u, i, o) = post_offset2(p, ops.get(3))?;
                if !user && rt == rn {
                    return Err(E::Empty);
                }
                return Ok(vec![c | 0x0400_0000 | i << 25 | u << 23 | w | lb | rn << 16 | rt << 12 | o]);
            }
            if user {
                // ldrt Rt, [Rn]: post-indexed by 0
                if *wb || *off != MemOff::None {
                    return Err(E::Operand);
                }
                return Ok(vec![c | 0x0480_0000 | 1 << 21 | lb | rn << 16 | rt << 12]);
            }
            let (u, i, o) = match off {
                MemOff::None => (1, 0, 0),
                MemOff::Imm { v, neg0 } => {
                    if *v < -4095 || *v > 4095 {
                        return Err(E::Operand);
                    }
                    ((!(*v < 0 || *neg0)) as u32, 0, v.unsigned_abs() as u32)
                }
                MemOff::Reg { neg, rm, shift } => {
                    let sh = match shift {
                        None => 0,
                        Some((k, n)) => shift_imm(*k, if *k == Shift::Rrx { None } else { Some(ShAmt::Imm(*n)) })?,
                    };
                    ((!neg) as u32, 1, sh | *rm as u32)
                }
            };
            if *wb && rt == rn {
                return Err(E::Empty);
            }
            if byte && !*wb && rt == 15 {
                return Err(E::Operand);
            }
            Ok(vec![c | 0x0400_0000 | i << 25 | 1 << 24 | u << 23 | (*wb as u32) << 21 | lb | rn << 16 | rt << 12 | o])
        }
        _ => Err(E::Operand),
    }
}

/// A post-index offset of addressing mode 2: (U, I, field)
fn post_offset2(p: &Op, shift: Option<&Op>) -> AR<(u32, u32, u32)> {
    match p {
        Op::Imm { v, neg0, .. } => {
            if shift.is_some() || *v < -4095 || *v > 4095 {
                return Err(E::Operand);
            }
            Ok(((!(*v < 0 || *neg0)) as u32, 0, v.unsigned_abs() as u32))
        }
        Op::Reg(m) | Op::RegNeg(m) => {
            let u = matches!(p, Op::Reg(_)) as u32;
            let sh = match shift {
                None => 0,
                Some(Op::Shift(k, amt)) => shift_imm(*k, *amt)?,
                _ => return Err(E::Operand),
            };
            Ok((u, 1, sh | *m as u32))
        }
        _ => Err(E::Operand),
    }
}

/// Halfword / signed / doubleword loads and stores (addressing mode 3).
fn ldst3(mn: &Mn, kind: &str, user: bool, ops: &[Op]) -> AR<u32> {
    let c = mn.cc() << 28;
    let (load, sh) = match kind {
        "ldrh" => (1, 0xB0),
        "strh" => (0, 0xB0),
        "ldrsb" => (1, 0xD0),
        "ldrsh" => (1, 0xF0),
        "ldrd" => (0, 0xD0),
        _ => (0, 0xF0), // strd
    };
    let dual = kind == "ldrd" || kind == "strd";
    let rt = reg(ops.first())?;
    let (rt2, mi) = if dual {
        match ops.get(1) {
            Some(Op::Reg(r2)) => (*r2 as u32, 2),
            _ => {
                if rt & 1 == 1 || rt == 14 {
                    return Err(E::Operand);
                }
                (rt + 1, 1)
            }
        }
    } else {
        (0, 1)
    };
    let Some(Op::Mem { base, off, wb, align: None }) = ops.get(mi) else { return Err(E::Operand) };
    let rn = *base as u32;
    let post = ops.get(mi + 1);
    if ops.len() > mi + 2 {
        return Err(E::Operand);
    }
    let field = |o: &Op| -> AR<(u32, u32, u32)> {
        match o {
            Op::Imm { v, neg0, .. } => {
                if *v < -255 || *v > 255 {
                    return Err(E::Feature);
                }
                let a = v.unsigned_abs() as u32;
                Ok(((!(*v < 0 || *neg0)) as u32, 1, (a & 0xF0) << 4 | (a & 0xF)))
            }
            Op::Reg(m) => Ok((1, 0, *m as u32)),
            Op::RegNeg(m) => Ok((0, 0, *m as u32)),
            _ => Err(E::Operand),
        }
    };
    let (p, w, (u, i, f)) = if let Some(po) = post {
        if *wb || *off != MemOff::None {
            return Err(E::Operand);
        }
        if dual && mi == 1 && matches!(po, Op::Reg(_) | Op::RegNeg(_)) {
            return Err(E::Operand);
        }
        (0, user as u32, field(po)?)
    } else if user {
        return Err(if *wb || *off != MemOff::None { E::Operand } else { E::Feature });
    } else {
        let f = match off {
            MemOff::None => (1, 1, 0),
            MemOff::Imm { v, neg0 } => field(&Op::Imm { v: *v, neg0: *neg0, hash: true })?,
            MemOff::Reg { neg, rm, shift: None } => ((!neg) as u32, 0, *rm as u32),
            MemOff::Reg { .. } => return Err(E::Operand),
        };
        (1, *wb as u32, f)
    };
    if user && load == 1 && i == 0 && rt == 15 {
        return Err(E::Operand);
    }
    let writeback = p == 0 || w == 1;
    if dual {
        if rt2 != rt + 1 || kind == "ldrd" && (rt == 14 || rt & 1 == 1) {
            return Err(E::Empty);
        }
        if kind == "ldrd" && writeback && (rn == rt || rn == rt2) {
            return Err(E::Empty);
        }
    } else if writeback && !user && rt == rn {
        return Err(E::Empty);
    }
    Ok(c | p << 24 | u << 23 | i << 22 | w << 21 | load << 20 | rn << 16 | rt << 12 | f | sh)
}

fn reg_mask(regs: &[LReg]) -> AR<u32> {
    let mut m = 0u32;
    for r in regs {
        match r {
            LReg::R(x) => m |= 1 << x,
            _ => return Err(E::Operand),
        }
    }
    Ok(m)
}

fn block(mn: &Mn, load: bool, pu: (u32, u32), ops: &[Op]) -> AR<u32> {
    let c = mn.cc() << 28;
    let (rn, wb) = match ops.first() {
        Some(Op::Reg(r)) => (*r as u32, false),
        Some(Op::RegWb(r)) => (*r as u32, true),
        _ => return Err(E::Operand),
    };
    let Some(Op::List { regs, caret }) = ops.get(1) else { return Err(E::Operand) };
    if ops.len() != 2 {
        return Err(E::Operand);
    }
    let m = reg_mask(regs)?;
    if *caret && wb && (!load || m & 0x8000 == 0) {
        return Err(E::Empty);
    }
    if load && wb && !*caret && m & (1 << rn) != 0 {
        return Err(E::Empty);
    }
    Ok(c | 0x0800_0000 | pu.0 << 24 | pu.1 << 23 | (*caret as u32) << 22 | (wb as u32) << 21 | (load as u32) << 20 | rn << 16 | m)
}

/// target - (pc + 8), wrapped to 32 bits as the assembler's fixup arithmetic does
fn branch_target(o: Option<&Op>, addr: u32) -> AR<i64> {
    let t = imm(o)?;
    Ok((t as u32).wrapping_sub(addr.wrapping_add(8)) as i32 as i64)
}

fn coproc(o: Option<&Op>) -> AR<u32> {
    match o {
        Some(Op::Ident(s)) => s
            .strip_prefix('p')
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| *n <= 15 && (!s[1..].starts_with('0') || s == "p0") && *n != 10 && *n != 11)
            .ok_or(E::Operand),
        _ => Err(E::Operand),
    }
}

fn creg(o: Option<&Op>) -> AR<u32> {
    match o {
        Some(Op::Ident(s)) => s.strip_prefix('c').and_then(|n| n.parse::<u32>().ok()).filter(|n| *n <= 15 && (!s[1..].starts_with('0') || s == "c0")).ok_or(E::Operand),
        _ => Err(E::Operand),
    }
}

fn psr_mask(s: &str) -> Option<(u32, u32)> {
    // (R bit, mask)
    let (reg, fields) = s.split_once('_').unwrap_or((s, ""));
    let r = match reg {
        "cpsr" | "apsr" => 0,
        "spsr" => 1,
        _ => return None,
    };
    if reg == "apsr" {
        return Some((
            0,
            match fields {
                "nzcvq" | "nzcvqg" | "g" | "" => match fields {
                    "nzcvq" | "" => 8,
                    "g" => 4,
                    "nzcvqg" => 12,
                    _ => return None,
                },
                _ => return None,
            },
        ));
    }
    if fields.is_empty() {
        return Some((r, 9));
    }
    let mut m = 0;
    for ch in fields.chars() {
        let b = match ch {
            'c' => 1,
            'x' => 2,
            's' => 4,
            'f' => 8,
            _ => return None,
        };
        if m & b != 0 {
            return None;
        }
        m |= b;
    }
    Some((r, m))
}

fn extend(mn: &Mn, ops: &[Op]) -> AR<Option<u32>> {
    let (op, acc) = match mn.base.as_str() {
        "sxtab16" => (0, true),
        "sxtb16" => (0, false),
        "sxtab" => (2, true),
        "sxtb" => (2, false),
        "sxtah" => (3, true),
        "sxth" => (3, false),
        "uxtab16" => (4, true),
        "uxtb16" => (4, false),
        "uxtab" => (6, true),
        "uxtb" => (6, false),
        "uxtah" => (7, true),
        "uxth" => (7, false),
        _ => return Ok(None),
    };
    let r = |i: usize| reg(ops.get(i));
    let rd = nopc(r(0)?)?;
    let (rn, mi) = if acc { (r(1)?, 2) } else { (15, 1) };
    let (rm, rot) = match (ops.get(mi), ops.get(mi + 1)) {
        (Some(Op::Reg(m)), None) if !acc || ops.len() == 3 => (*m as u32, 0),
        (Some(Op::Reg(m)), None) => (*m as u32, 0),
        (Some(Op::Reg(m)), Some(Op::Shift(Shift::Ror, Some(ShAmt::Imm(n))))) if matches!(n, 0 | 8 | 16 | 24) => (*m as u32, (*n as u32) / 8),
        _ => {
            // `sxtb r0, r1` written with two operands where an accumulate form takes three, or a bad rotation
            if !acc && ops.len() == 1 {
                (rd, 0)
            } else {
                return Err(E::Operand);
            }
        }
    };
    nopc(rm)?;
    Ok(Some(mn.cc() << 28 | 0x0680_0070 | op << 20 | rn << 16 | rd << 12 | rot << 10 | rm))
}

fn parallel(mn: &Mn, ops: &[Op]) -> AR<Option<u32>> {
    let b = mn.base.as_str();
    let (pre, rest) = ["uq", "uh", "sh", "s", "q", "u"].iter().find_map(|p| b.strip_prefix(p).map(|r| (*p, r))).unwrap_or(("", b));
    let op1 = match pre {
        "s" => 1,
        "q" => 2,
        "sh" => 3,
        "u" => 5,
        "uq" => 6,
        "uh" => 7,
        _ => return Ok(None),
    };
    let op2 = match rest {
        "add16" => 0,
        "asx" | "addsubx" => 1,
        "sax" | "subaddx" => 2,
        "sub16" => 3,
        "add8" => 4,
        "sub8" => 7,
        _ => return Ok(None),
    };
    if mn.s {
        return Err(E::Mnemonic);
    }
    let r = |i: usize| reg(ops.get(i)).and_then(nopc);
    if ops.len() != 3 {
        return Err(E::Operand);
    }
    Ok(Some(mn.cc() << 28 | 0x0600_0F10 | op1 << 20 | r(1)? << 16 | r(0)? << 12 | op2 << 5 | r(2)?))
}

// ---------------------------------------------------------------------------------------------- VFP

fn sreg(o: Option<&Op>) -> AR<u32> {
    match o {
        Some(Op::SReg(r)) => Ok(*r as u32),
        _ => Err(E::Operand),
    }
}

fn dreg(o: Option<&Op>) -> AR<u32> {
    match o {
        Some(Op::DReg(r)) if *r >= 16 => Err(not3ds("d16-d31 are VFPv3-D32 registers")),
        Some(Op::DReg(r)) => Ok(*r as u32),
        _ => Err(E::Operand),
    }
}

/// Vd / Vn / Vm fields of a single (`s`) or double register.
fn vd(r: u32, dbl: bool) -> u32 {
    if dbl {
        (r & 15) << 12 | (r >> 4) << 22
    } else {
        (r >> 1) << 12 | (r & 1) << 22
    }
}
fn vn(r: u32, dbl: bool) -> u32 {
    if dbl {
        (r & 15) << 16 | (r >> 4) << 7
    } else {
        (r >> 1) << 16 | (r & 1) << 7
    }
}
fn vm(r: u32, dbl: bool) -> u32 {
    if dbl {
        (r & 15) | (r >> 4) << 5
    } else {
        (r >> 1) | (r & 1) << 5
    }
}

/// `.f32` / `.f64` -> double?
fn fsize(mn: &Mn) -> AR<bool> {
    match mn.suffixes.as_slice() {
        [s] if s == ".f32" => Ok(false),
        [s] if s == ".f64" => Ok(true),
        [s] if s == ".f16" => Err(E::Feature),
        [] => Err(E::Operand),
        _ => Err(not3ds("Advanced SIMD (NEON) data type")),
    }
}

fn vreg(o: Option<&Op>, dbl: bool) -> AR<u32> {
    if dbl {
        dreg(o)
    } else {
        sreg(o)
    }
}

fn neon_check(ops: &[Op]) -> AR<()> {
    if ops.iter().any(|o| matches!(o, Op::QReg(_))) {
        return Err(not3ds("Advanced SIMD (NEON) register"));
    }
    if ops.iter().any(|o| matches!(o, Op::DReg(r) if *r >= 16)) {
        return Err(not3ds("d16-d31 are VFPv3-D32 registers"));
    }
    Ok(())
}

fn vfp(mn: &Mn, ops: &[Op]) -> AR<Option<Vec<u32>>> {
    let c = mn.cc() << 28;
    let b = mn.base.as_str();
    if !b.starts_with('v') && !b.starts_with("fldm") && !b.starts_with("fstm") {
        return Ok(None);
    }
    neon_check(ops)?;
    if mn.s {
        return Err(E::Mnemonic);
    }
    let three = |opc: u32, op: u32| -> AR<Vec<u32>> {
        let dbl = fsize(mn)?;
        let (d, n, m) = match ops.len() {
            3 => (vreg(ops.first(), dbl)?, vreg(ops.get(1), dbl)?, vreg(ops.get(2), dbl)?),
            2 if matches!(b, "vadd" | "vsub" | "vmul" | "vdiv") => (vreg(ops.first(), dbl)?, vreg(ops.first(), dbl)?, vreg(ops.get(1), dbl)?),
            _ => return Err(E::Operand),
        };
        Ok(vec![c | 0x0E00_0A00 | opc | (dbl as u32) << 8 | op << 6 | vd(d, dbl) | vn(n, dbl) | vm(m, dbl)])
    };
    let two = |opc2: u32, bits76: u32| -> AR<Vec<u32>> {
        let dbl = if b == "vsqrt" && mn.suffixes.is_empty() { matches!(ops.first(), Some(Op::DReg(_))) } else { fsize(mn)? };
        if ops.len() != 2 {
            return Err(E::Operand);
        }
        let (d, m) = (vreg(ops.first(), dbl)?, vreg(ops.get(1), dbl)?);
        Ok(vec![c | 0x0EB0_0A00 | opc2 << 16 | (dbl as u32) << 8 | bits76 << 6 | vd(d, dbl) | vm(m, dbl)])
    };
    let w = match b {
        "vmla" => three(0, 0)?,
        "vmls" => three(0, 1)?,
        "vnmls" => three(0x0010_0000, 0)?,
        "vnmla" => three(0x0010_0000, 1)?,
        "vmul" => three(0x0020_0000, 0)?,
        "vnmul" => three(0x0020_0000, 1)?,
        "vadd" => three(0x0030_0000, 0)?,
        "vsub" => three(0x0030_0000, 1)?,
        "vdiv" => three(0x0080_0000, 0)?,
        "vfma" | "vfms" | "vfnma" | "vfnms" => return Err(E::Feature),
        "vabs" => two(0, 3)?,
        "vneg" => two(1, 1)?,
        "vsqrt" => two(1, 3)?,
        "vcmp" | "vcmpe" => {
            let dbl = fsize(mn)?;
            let e = (b == "vcmpe") as u32;
            let d = vreg(ops.first(), dbl)?;
            match ops.get(1) {
                Some(Op::Imm { v: 0, .. }) | Some(Op::FImm(0.0)) if ops.len() == 2 => {
                    vec![c | 0x0EB5_0A40 | e << 7 | (dbl as u32) << 8 | vd(d, dbl)]
                }
                _ => two(4, e << 1 | 1)?,
            }
        }
        "vcvt" | "vcvtr" => vcvt(mn, ops)?,
        "vmov" => vmov(mn, ops)?,
        "vldr" | "vstr" => {
            let load = (b == "vldr") as u32;
            let dbl = match mn.suffixes.as_slice() {
                [] => matches!(ops.first(), Some(Op::DReg(_))),
                [s] if s == ".32" || s == ".f32" || s == ".64" || s == ".f64" => s.ends_with("64"),
                [s] if s == ".16" || s == ".f16" => return Err(E::Feature),
                _ => return Err(E::Operand),
            };
            let d = vreg(ops.first(), dbl)?;
            let Some(Op::Mem { base, off, wb: false, align: None }) = ops.get(1) else { return Err(E::Operand) };
            if ops.len() != 2 {
                return Err(E::Operand);
            }
            let (u, imm8) = match off {
                MemOff::None => (1, 0),
                MemOff::Imm { v, neg0 } => {
                    if *v % 4 != 0 || *v < -1020 || *v > 1020 {
                        return Err(E::Operand);
                    }
                    ((!(*v < 0 || *neg0)) as u32, (v.unsigned_abs() / 4) as u32)
                }
                _ => return Err(E::Operand),
            };
            vec![c | 0x0D00_0A00 | u << 23 | load << 20 | (*base as u32) << 16 | vd(d, dbl) | (dbl as u32) << 8 | imm8]
        }
        "vldmia" | "vldmdb" | "vstmia" | "vstmdb" | "vldm" | "vstm" | "vpush" | "vpop" => {
            let (load, db, rn, wb, list) = match b {
                "vpush" => (0, true, 13, true, ops.first()),
                "vpop" => (1, false, 13, true, ops.first()),
                _ => {
                    let (rn, wb) = match ops.first() {
                        Some(Op::Reg(r)) => (*r as u32, false),
                        Some(Op::RegWb(r)) => (*r as u32, true),
                        _ => return Err(E::Operand),
                    };
                    ((b.starts_with("vld")) as u32, b.ends_with("db"), rn, wb, ops.get(1))
                }
            };
            let n_ops = if b == "vpush" || b == "vpop" { 1 } else { 2 };
            if ops.len() != n_ops {
                return Err(E::Operand);
            }
            if db && !wb {
                return Err(E::Operand);
            }
            let Some(Op::List { regs, caret: false }) = list else { return Err(E::Operand) };
            let (dbl, first, count) = match regs.as_slice() {
                [LReg::S(f), ..] => {
                    let mut k = *f;
                    for r in regs {
                        if *r != LReg::S(k) {
                            return Err(E::Operand);
                        }
                        k += 1;
                    }
                    (false, *f as u32, regs.len() as u32)
                }
                [LReg::D(f), ..] => {
                    let mut k = *f;
                    for r in regs {
                        if *r != LReg::D(k) {
                            return Err(E::Operand);
                        }
                        if k >= 16 {
                            return Err(not3ds("d16-d31 are VFPv3-D32 registers"));
                        }
                        k += 1;
                    }
                    if regs.len() > 16 {
                        return Err(E::Operand);
                    }
                    (true, *f as u32, regs.len() as u32 * 2)
                }
                _ => return Err(E::Operand),
            };
            let pu = if db { 0x0100_0000 } else { 0x0080_0000 };
            vec![c | 0x0C00_0A00 | pu | (wb as u32) << 21 | load << 20 | rn << 16 | vd(first, dbl) | (dbl as u32) << 8 | count]
        }
        "fldmiax" | "fldmdbx" | "fstmiax" | "fstmdbx" => {
            let load = (b.starts_with("fld")) as u32;
            let db = b.contains("db");
            let (rn, wb) = match ops.first() {
                Some(Op::Reg(r)) => (*r as u32, false),
                Some(Op::RegWb(r)) => (*r as u32, true),
                _ => return Err(E::Operand),
            };
            if db && !wb || ops.len() != 2 {
                return Err(E::Operand);
            }
            let Some(Op::List { regs, caret: false }) = ops.get(1) else { return Err(E::Operand) };
            let Some(LReg::D(f)) = regs.first() else { return Err(E::Operand) };
            for (k, r) in regs.iter().enumerate() {
                if *r != LReg::D(f + k as u8) {
                    return Err(E::Operand);
                }
            }
            if *f as usize + regs.len() > 16 {
                return Err(not3ds("d16-d31 are VFPv3-D32 registers"));
            }
            let pu = if db { 0x0100_0000 } else { 0x0080_0000 };
            vec![c | 0x0C00_0B00 | pu | (wb as u32) << 21 | load << 20 | rn << 16 | vd(*f as u32, true) | (regs.len() as u32 * 2 + 1)]
        }
        "vmrs" | "vmsr" => {
            if !mn.suffixes.is_empty() {
                return Err(E::Operand);
            }
            let sys = |s: &str| -> Option<u32> {
                Some(match s {
                    "fpsid" => 0,
                    "fpscr" => 1,
                    "mvfr1" => 6,
                    "mvfr0" => 7,
                    "fpexc" => 8,
                    "fpinst" => 9,
                    "fpinst2" => 10,
                    _ => return None,
                })
            };
            if b == "vmrs" {
                let (rt, is_apsr) = match ops.first() {
                    Some(Op::Reg(r)) => (*r as u32, false),
                    Some(Op::Ident(s)) if s == "apsr_nzcv" => (15, true),
                    _ => return Err(E::Operand),
                };
                let Some(Op::Ident(s)) = ops.get(1) else { return Err(E::Operand) };
                let n = sys(s).ok_or(E::Operand)?;
                if is_apsr && n != 1 {
                    return Err(E::Operand);
                }
                vec![c | 0x0EF0_0A10 | n << 16 | rt << 12]
            } else {
                let Some(Op::Ident(s)) = ops.first() else { return Err(E::Operand) };
                let n = sys(s).ok_or(E::Operand)?;
                let rt = reg(ops.get(1))?;
                vec![c | 0x0EE0_0A10 | n << 16 | rt << 12]
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(w))
}

fn vcvt(mn: &Mn, ops: &[Op]) -> AR<Vec<u32>> {
    let c = mn.cc() << 28;
    let r = mn.base == "vcvtr";
    let sfx: Vec<&str> = mn.suffixes.iter().map(String::as_str).collect();
    let [to, from] = sfx.as_slice() else { return Err(E::Operand) };
    match (*to, *from) {
        (".f64", ".f32") | (".f32", ".f64") if !r => {
            let dbl_src = *from == ".f64";
            if ops.len() != 2 {
                return Err(E::Operand);
            }
            let d = vreg(ops.first(), !dbl_src)?;
            let m = vreg(ops.get(1), dbl_src)?;
            Ok(vec![c | 0x0EB7_0AC0 | (dbl_src as u32) << 8 | vd(d, !dbl_src) | vm(m, dbl_src)])
        }
        (".f32" | ".f64", ".s32" | ".u32") if ops.len() == 2 && !r => {
            let dbl = *to == ".f64";
            let d = vreg(ops.first(), dbl)?;
            let m = sreg(ops.get(1))?;
            let signed = (*from == ".s32") as u32;
            Ok(vec![c | 0x0EB8_0A40 | signed << 7 | (dbl as u32) << 8 | vd(d, dbl) | vm(m, false)])
        }
        (".s32" | ".u32", ".f32" | ".f64") if ops.len() == 2 => {
            let dbl = *from == ".f64";
            let d = sreg(ops.first())?;
            let m = vreg(ops.get(1), dbl)?;
            let signed = (*to == ".s32") as u32;
            Ok(vec![c | 0x0EBC_0A40 | signed << 16 | (!r as u32) << 7 | (dbl as u32) << 8 | vd(d, false) | vm(m, dbl)])
        }
        // fixed point (VFPv3): vcvt.<f>.<fx> Vd, Vd, #fbits
        (f, x) if ops.len() == 3 && !r && matches!(f, ".f32" | ".f64" | ".s16" | ".u16" | ".s32" | ".u32") && matches!(x, ".f32" | ".f64" | ".s16" | ".u16" | ".s32" | ".u32") => {
            let to_fixed = f.starts_with(".s") || f.starts_with(".u");
            let (fl, fx) = if to_fixed { (x, f) } else { (f, x) };
            if fl.starts_with(".s") || fl.starts_with(".u") || fx.starts_with(".f") {
                return Err(E::Operand);
            }
            let dbl = fl == ".f64";
            let d = vreg(ops.first(), dbl)?;
            let d2 = vreg(ops.get(1), dbl)?;
            if d != d2 {
                return Err(E::Operand);
            }
            let size = if fx.ends_with("32") { 32 } else { 16 };
            let fbits = imm(ops.get(2))?;
            if fbits < (size == 16) as i64 * 0 || fbits > size {
                return Err(E::Operand);
            }
            if size == 32 && fbits < 1 || size == 16 && fbits < 0 {
                return Err(E::Operand);
            }
            let imm5 = (size - fbits) as u32;
            let u = fx.starts_with(".u") as u32;
            let sx = (size == 32) as u32;
            Ok(vec![c | 0x0EBA_0A40 | (to_fixed as u32) << 18 | u << 16 | vd(d, dbl) | (dbl as u32) << 8 | sx << 7 | (imm5 & 1) << 5 | imm5 >> 1])
        }
        (".f32" | ".f16", ".f16" | ".f32") => Err(E::Feature),
        _ => Err(E::Operand),
    }
}

/// VFPv3 `vmov.f32 Sd, #imm`: the 8-bit float encoding.
fn vfp_imm8(v: f64, dbl: bool) -> Option<u32> {
    let bits = if dbl { v.to_bits() } else { (v as f32).to_bits() as u64 };
    if !dbl && (v as f32) as f64 != v {
        return None;
    }
    let (exp_bits, man_bits) = if dbl { (11, 52) } else { (8, 23) };
    let sign = (bits >> (exp_bits + man_bits)) & 1;
    let exp = ((bits >> man_bits) & ((1 << exp_bits) - 1)) as i64 - ((1 << (exp_bits - 1)) - 1);
    let man = bits & ((1u64 << man_bits) - 1);
    if man & ((1u64 << (man_bits - 4)) - 1) != 0 || !(-3..=4).contains(&exp) {
        return None;
    }
    let e3 = ((exp + 3) as u32) ^ 4; // b NOT(b) b b encoding: exp-3 .. exp+4 -> 0..7 with bit2 inverted
    Some((sign as u32) << 7 | e3 << 4 | (man >> (man_bits - 4)) as u32)
}

fn vmov(mn: &Mn, ops: &[Op]) -> AR<Vec<u32>> {
    let c = mn.cc() << 28;
    let sfx: Vec<&str> = mn.suffixes.iter().map(String::as_str).collect();
    match (sfx.as_slice(), ops) {
        ([] | [".32"] | [".f32"], [Op::SReg(n), Op::Reg(t)]) => Ok(vec![c | 0x0E00_0A10 | vn(*n as u32, false) | (*t as u32) << 12]),
        ([] | [".32"] | [".f32"], [Op::Reg(t), Op::SReg(n)]) => Ok(vec![c | 0x0E10_0A10 | vn(*n as u32, false) | (*t as u32) << 12]),
        ([] | [".f64"] | [".64"], [Op::DReg(m), Op::Reg(t), Op::Reg(t2)]) => {
            let m = dreg(Some(&Op::DReg(*m)))?;
            Ok(vec![c | 0x0C40_0B10 | (*t2 as u32) << 16 | (*t as u32) << 12 | vm(m, true)])
        }
        ([] | [".f64"] | [".64"], [Op::Reg(t), Op::Reg(t2), Op::DReg(m)]) => {
            let m = dreg(Some(&Op::DReg(*m)))?;
            Ok(vec![c | 0x0C50_0B10 | (*t2 as u32) << 16 | (*t as u32) << 12 | vm(m, true)])
        }
        ([] | [".f32"], [Op::SReg(m), Op::SReg(_), Op::Reg(t), Op::Reg(t2)]) => {
            if *m == 31 {
                return Err(E::Operand);
            }
            Ok(vec![c | 0x0C40_0A10 | (*t2 as u32) << 16 | (*t as u32) << 12 | vm(*m as u32, false)])
        }
        ([] | [".f32"], [Op::Reg(t), Op::Reg(t2), Op::SReg(m), Op::SReg(_)]) => {
            if *m == 31 {
                return Err(E::Operand);
            }
            Ok(vec![c | 0x0C50_0A10 | (*t2 as u32) << 16 | (*t as u32) << 12 | vm(*m as u32, false)])
        }
        ([] | [".32"], [Op::DIdx(d, i), Op::Reg(t)]) if *i <= 1 => {
            let d = dreg(Some(&Op::DReg(*d)))?;
            Ok(vec![c | 0x0E00_0B10 | (*i as u32) << 21 | (d & 15) << 16 | (d >> 4) << 7 | (*t as u32) << 12])
        }
        ([] | [".32"], [Op::Reg(t), Op::DIdx(d, i)]) if *i <= 1 => {
            let d = dreg(Some(&Op::DReg(*d)))?;
            Ok(vec![c | 0x0E10_0B10 | (*i as u32) << 21 | (d & 15) << 16 | (d >> 4) << 7 | (*t as u32) << 12])
        }
        ([".f32"] | [], [Op::SReg(d), Op::SReg(m)]) => Ok(vec![c | 0x0EB0_0A40 | vd(*d as u32, false) | vm(*m as u32, false)]),
        ([".f64"], [Op::DReg(_), Op::DReg(_)]) => {
            let (d, m) = (dreg(ops.first())?, dreg(ops.get(1))?);
            Ok(vec![c | 0x0EB0_0B40 | vd(d, true) | vm(m, true)])
        }
        ([".f32"], [Op::DReg(_), Op::FImm(_)]) => Err(not3ds("NEON vmov.f32 Dd, #imm")),
        ([".f32"] | [".f64"], [d, Op::FImm(f)]) => {
            let dbl = sfx[0] == ".f64";
            let dd = vreg(Some(d), dbl)?;
            let i8 = vfp_imm8(*f, dbl).ok_or(E::Operand)?;
            Ok(vec![c | 0x0EB0_0A00 | (i8 >> 4) << 16 | (i8 & 15) | vd(dd, dbl) | (dbl as u32) << 8])
        }
        ([], [Op::DReg(_), Op::DReg(_)]) => Err(not3ds("vmov Dd, Dm without .f64 is the NEON vorr")),
        _ => Err(E::Operand),
    }
}

// ---------------------------------------------------------------------------------------------- dispatch

pub fn encode(mn: &Mn, ops: &[Op], addr: u32) -> AR<Vec<u32>> {
    let c = mn.cc() << 28;
    let b = mn.base.as_str();
    // width / data type suffixes: ".w" is accepted and ignored in ARM state; VFP names its types
    if !b.starts_with('v') && !mn.suffixes.iter().all(|s| s == ".w") {
        return Err(if mn.suffixes.iter().any(|s| s == ".n") { E::Operand } else { E::Mnemonic });
    }
    if let Some(op) = dp_opcode(b) {
        return data_proc(mn, op, ops).map(|w| vec![w]);
    }
    if let Some(w) = multiply(mn, ops)? {
        return Ok(vec![w]);
    }
    if let Some(w) = vfp(mn, ops)? {
        return Ok(w);
    }
    if let Some(w) = extend(mn, ops)? {
        return Ok(vec![w]);
    }
    if let Some(w) = parallel(mn, ops)? {
        return Ok(vec![w]);
    }
    if mn.s && !matches!(b, "lsl" | "lsr" | "asr" | "ror" | "rrx" | "neg") {
        return Err(E::Mnemonic);
    }
    let one = |w: u32| Ok(vec![w]);
    match b {
        "lsl" => shift_alias(mn, Shift::Lsl, ops).map(|w| vec![w]),
        "lsr" => shift_alias(mn, Shift::Lsr, ops).map(|w| vec![w]),
        "asr" => shift_alias(mn, Shift::Asr, ops).map(|w| vec![w]),
        "ror" => shift_alias(mn, Shift::Ror, ops).map(|w| vec![w]),
        "rrx" => shift_alias(mn, Shift::Rrx, ops).map(|w| vec![w]),
        "neg" => {
            if ops.len() != 2 {
                return Err(E::Operand);
            }
            data_proc(&Mn { base: "rsb".into(), ..mn.clone() }, 3, &[ops[0].clone(), ops[1].clone(), Op::Imm { v: 0, neg0: false, hash: true }]).map(|w| vec![w])
        }
                "movw" | "movt" => {
            if ops.len() != 2 {
                return Err(E::Operand);
            }
            let rd = reg(ops.first())?;
            if b == "movt" && rd == 15 {
                return Err(E::Operand);
            }
            let v = imm_range(ops.get(1), 0, 0xFFFF)?;
            let op = if b == "movw" { 0x0300_0000 } else { 0x0340_0000 };
            one(c | op | (v >> 12) << 16 | rd << 12 | (v & 0xFFF))
        }
        "ldr" | "str" | "ldrb" | "strb" => ldst(mn, b.starts_with("ldr"), b.ends_with('b'), false, ops, addr),
        "ldrt" | "strt" | "ldrbt" | "strbt" => ldst(mn, b.starts_with("ldr"), b.contains('b'), true, ops, addr),
        "ldrh" | "strh" | "ldrsb" | "ldrsh" | "ldrd" | "strd" => ldst3(mn, b, false, ops).map(|w| vec![w]),
        "ldrht" | "strht" | "ldrsbt" | "ldrsht" => ldst3(mn, &b[..b.len() - 1], true, ops).map(|w| vec![w]),
        "ldm" | "ldmia" | "ldmfd" => block(mn, true, (0, 1), ops).map(|w| vec![w]),
        "ldmib" => block(mn, true, (1, 1), ops).map(|w| vec![w]),
        "ldmda" => block(mn, true, (0, 0), ops).map(|w| vec![w]),
        "ldmdb" | "ldmea" => block(mn, true, (1, 0), ops).map(|w| vec![w]),
        "stm" | "stmia" | "stmea" => block(mn, false, (0, 1), ops).map(|w| vec![w]),
        "stmib" => block(mn, false, (1, 1), ops).map(|w| vec![w]),
        "stmda" => block(mn, false, (0, 0), ops).map(|w| vec![w]),
        "stmdb" | "stmfd" => block(mn, false, (1, 0), ops).map(|w| vec![w]),
        "push" | "pop" => {
            let Some(Op::List { regs, caret: false }) = ops.first() else { return Err(E::Operand) };
            if ops.len() != 1 {
                return Err(E::Operand);
            }
            let m = reg_mask(regs)?;
            if b == "pop" && m & (1 << 13) != 0 {
                return Err(E::Empty);
            }
            if m.count_ones() == 1 {
                let rt = m.trailing_zeros();
                return one(if b == "push" { c | 0x052D_0004 | rt << 12 } else { c | 0x049D_0004 | rt << 12 });
            }
            one(if b == "push" { c | 0x092D_0000 | m } else { c | 0x08BD_0000 | m })
        }
        "b" | "bl" => {
            if ops.len() != 1 {
                return Err(E::Operand);
            }
            let off = branch_target(ops.first(), addr)?;
            one(c | 0x0A00_0000 | ((b == "bl") as u32) << 24 | ((off >> 2) as u32 & 0xFF_FFFF))
        }
        "blx" => match ops {
            [Op::Reg(r)] => one(c | 0x012F_FF30 | *r as u32),
            [Op::Imm { .. }] => {
                if mn.cond.is_some_and(|x| x != 14) {
                    return Err(E::Operand);
                }
                let off = branch_target(ops.first(), addr)?;
                one(0xFA00_0000 | ((off as u32 >> 1) & 1) << 24 | ((off >> 2) as u32 & 0xFF_FFFF))
            }
            _ => Err(E::Operand),
        },
        "bx" => one(c | 0x012F_FF10 | reg(ops.first())?).and_then(|w| if ops.len() == 1 { Ok(w) } else { Err(E::Operand) }),
        "bxj" => one(c | 0x012F_FF20 | reg(ops.first())?),
        "clz" => {
            if ops.len() != 2 {
                return Err(E::Operand);
            }
            one(c | 0x016F_0F10 | reg(ops.first())? << 12 | reg(ops.get(1))?)
        }
        "rev" | "rev16" | "revsh" | "rbit" => {
            if ops.len() != 2 {
                return Err(E::Operand);
            }
            let op = match b {
                "rev" => 0x06BF_0F30,
                "rev16" => 0x06BF_0FB0,
                "revsh" => 0x06FF_0FB0,
                _ => 0x06FF_0F30,
            };
            one(c | op | reg(ops.first())? << 12 | reg(ops.get(1))?)
        }
        "sel" => {
            if ops.len() != 3 {
                return Err(E::Operand);
            }
            let r = |i: usize| reg(ops.get(i));
            one(c | 0x0680_0FB0 | r(1)? << 16 | r(0)? << 12 | r(2)?)
        }
        "qadd" | "qsub" | "qdadd" | "qdsub" => {
            if ops.len() != 3 {
                return Err(E::Operand);
            }
            let op = match b {
                "qadd" => 0,
                "qsub" => 1,
                "qdadd" => 2,
                _ => 3,
            };
            let r = |i: usize| reg(ops.get(i)).and_then(nopc);
            one(c | 0x0100_0050 | op << 21 | r(2)? << 16 | r(0)? << 12 | r(1)?)
        }
        "pkhbt" | "pkhtb" => {
            let r = |i: usize| reg(ops.get(i)).and_then(nopc);
            let (rd, rn, rm) = (r(0)?, r(1)?, r(2)?);
            match (b, ops.get(3)) {
                (_, None) if ops.len() == 3 => {
                    // pkhtb without a shift is pkhbt with the sources swapped
                    if b == "pkhtb" {
                        one(c | 0x0680_0010 | rm << 16 | rd << 12 | rn)
                    } else {
                        one(c | 0x0680_0010 | rn << 16 | rd << 12 | rm)
                    }
                }
                ("pkhbt", Some(Op::Shift(Shift::Lsl, Some(ShAmt::Imm(n))))) if (0..=31).contains(n) => one(c | 0x0680_0010 | rn << 16 | rd << 12 | (*n as u32) << 7 | rm),
                ("pkhtb", Some(Op::Shift(Shift::Asr, Some(ShAmt::Imm(n))))) if (1..=32).contains(n) => one(c | 0x0680_0050 | rn << 16 | rd << 12 | ((*n as u32) & 31) << 7 | rm),
                _ => Err(E::Operand),
            }
        }
        "ssat" | "usat" => {
            let rd = reg(ops.first()).and_then(nopc)?;
            let sat = if b == "ssat" { imm_range(ops.get(1), 1, 32)? - 1 } else { imm_range(ops.get(1), 0, 31)? };
            let rn = reg(ops.get(2)).and_then(nopc)?;
            let (sh, n) = match ops.get(3) {
                None => (0, 0),
                Some(Op::Shift(Shift::Lsl, Some(ShAmt::Imm(n)))) if (0..=31).contains(n) => (0, *n as u32),
                Some(Op::Shift(Shift::Asr, Some(ShAmt::Imm(n)))) if (1..=32).contains(n) => (1, *n as u32 & 31),
                _ => return Err(E::Operand),
            };
            if ops.len() > 4 {
                return Err(E::Operand);
            }
            let op = if b == "ssat" { 0x06A0_0010 } else { 0x06E0_0010 };
            one(c | op | sat << 16 | rd << 12 | n << 7 | sh << 6 | rn)
        }
        "ssat16" | "usat16" => {
            if ops.len() != 3 {
                return Err(E::Operand);
            }
            let rd = reg(ops.first()).and_then(nopc)?;
            let sat = if b == "ssat16" { imm_range(ops.get(1), 1, 16)? - 1 } else { imm_range(ops.get(1), 0, 15)? };
            let rn = reg(ops.get(2)).and_then(nopc)?;
            let op = if b == "ssat16" { 0x06A0_0F30 } else { 0x06E0_0F30 };
            one(c | op | sat << 16 | rd << 12 | rn)
        }
        "bfc" | "bfi" | "sbfx" | "ubfx" => {
            let rd = if b == "bfc" { reg(ops.first())? } else { reg(ops.first()).and_then(nopc)? };
            let (rn, k) = match b {
                "bfc" => (15, 1),
                "bfi" => (reg(ops.get(1))?, 2),
                _ => (reg(ops.get(1)).and_then(nopc)?, 2),
            };
            if ops.len() != k + 2 {
                return Err(E::Operand);
            }
            let lsb = imm_range(ops.get(k), 0, 31)?;
            let width = imm_range(ops.get(k + 1), 1, 32)?;
            if b == "bfc" || b == "bfi" {
                if lsb + width > 32 {
                    return Err(E::Operand);
                }
                one(c | 0x07C0_0010 | (lsb + width - 1) << 16 | rd << 12 | lsb << 7 | rn)
            } else {
                if width > 32 - lsb {
                    return Err(E::Empty);
                }
                let op = if b == "sbfx" { 0x07A0_0050 } else { 0x07E0_0050 };
                one(c | op | (width - 1) << 16 | rd << 12 | lsb << 7 | rn)
            }
        }
        "mrs" => {
            if ops.len() != 2 {
                return Err(E::Operand);
            }
            let rd = reg(ops.first()).and_then(nopc)?;
            let r = match ops.get(1) {
                Some(Op::Ident(s)) if s == "apsr" || s == "cpsr" => 0,
                Some(Op::Ident(s)) if s == "spsr" => 1,
                _ => return Err(E::Operand),
            };
            one(c | 0x010F_0000 | r << 22 | rd << 12)
        }
        "msr" => {
            let Some(Op::Ident(s)) = ops.first() else { return Err(E::Operand) };
            let (r, mask) = psr_mask(s).ok_or(E::Operand)?;
            match ops.get(1) {
                Some(Op::Reg(m)) if ops.len() == 2 => one(c | 0x0120_F000 | r << 22 | mask << 16 | *m as u32),
                Some(Op::Imm { v, .. }) if ops.len() == 2 => {
                    let e = so_imm(imm32(*v)?).ok_or(E::Operand)?;
                    one(c | 0x0320_F000 | r << 22 | mask << 16 | e)
                }
                _ => Err(E::Operand),
            }
        }
        "svc" | "swi" => one(c | 0x0F00_0000 | imm_range(ops.first(), 0, 0xFF_FFFF)?).and_then(|w| if ops.len() == 1 { Ok(w) } else { Err(E::Operand) }),
        "bkpt" => {
            if mn.cond.is_some_and(|x| x != 14) {
                return Err(E::Mnemonic);
            }
            let v = if ops.is_empty() { 0 } else { imm_range(ops.first(), 0, 0xFFFF)? };
            one(0xE120_0070 | (v >> 4) << 8 | (v & 15))
        }
        "nop" | "yield" | "wfe" | "wfi" | "sev" => {
            if !ops.is_empty() {
                return Err(E::Operand);
            }
            let h = match b {
                "nop" => 0,
                "yield" => 1,
                "wfe" => 2,
                "wfi" => 3,
                _ => 4,
            };
            one(c | 0x0320_F000 | h)
        }
        "dbg" => one(c | 0x0320_F0F0 | imm_range(ops.first(), 0, 15)?),
        "hint" => one(c | 0x0320_F000 | imm_range(ops.first(), 0, 239)?),
        "cps" => {
            if mn.cond.is_some_and(|x| x != 14) {
                return Err(E::Mnemonic);
            }
            match (mn.imod, ops) {
                (None, [Op::Imm { v, .. }]) if (0..=31).contains(v) => one(0xF102_0000 | *v as u32),
                (Some(im), [Op::Ident(f), rest @ ..]) => {
                    let mut a = 0;
                    for ch in f.chars() {
                        a |= match ch {
                            'a' => 4,
                            'i' => 2,
                            'f' => 1,
                            _ => return Err(E::Operand),
                        };
                    }
                    let (m, mode) = match rest {
                        [] => (0, 0),
                        [Op::Imm { v, .. }] if (0..=31).contains(v) => (1, *v as u32),
                        _ => return Err(E::Operand),
                    };
                    one(0xF100_0000 | im << 18 | m << 17 | a << 6 | mode)
                }
                _ => Err(E::Operand),
            }
        }
        "setend" => {
            if mn.cond.is_some_and(|x| x != 14) {
                return Err(E::Mnemonic);
            }
            match ops {
                [Op::Ident(e)] if e == "be" => one(0xF101_0200),
                [Op::Ident(e)] if e == "le" => one(0xF101_0000),
                _ => Err(E::Operand),
            }
        }
        "clrex" => {
            if mn.cond.is_some_and(|x| x != 14) || !ops.is_empty() {
                return Err(E::Mnemonic);
            }
            one(0xF57F_F01F)
        }
        "dmb" | "dsb" | "isb" => {
            if mn.cond.is_some_and(|x| x != 14) {
                return Err(E::Mnemonic);
            }
            let opt = match ops.first() {
                None => 15,
                Some(Op::Ident(s)) => match s.as_str() {
                    "sy" => 15,
                    "st" => 14,
                    "ld" => 13,
                    "ish" => 11,
                    "ishst" => 10,
                    "ishld" => 9,
                    "nsh" | "un" => 7,
                    "nshst" | "unst" => 6,
                    "nshld" => 5,
                    "osh" => 3,
                    "oshst" => 2,
                    "oshld" => 1,
                    _ => return Err(E::Operand),
                },
                Some(Op::Imm { v, .. }) if (0..=15).contains(v) => *v as u32,
                _ => return Err(E::Operand),
            };
            let op = match b {
                "dmb" => 0xF57F_F050,
                "dsb" => 0xF57F_F040,
                _ => 0xF57F_F060,
            };
            one(op | opt)
        }
        "pld" | "pldw" | "pli" => {
            if mn.cond.is_some_and(|x| x != 14) {
                return Err(E::Mnemonic);
            }
            let Some(Op::Mem { base, off, wb: false, align: None }) = ops.first() else { return Err(E::Operand) };
            if ops.len() != 1 {
                return Err(E::Operand);
            }
            let r = if b == "pld" { 1 << 22 } else { 0 };
            let top = if b == "pli" { 0xF450_F000 } else { 0xF510_F000 };
            match off {
                MemOff::None => one(top | r | 1 << 23 | (*base as u32) << 16),
                MemOff::Imm { v, neg0 } => {
                    if *v < -4095 || *v > 4095 {
                        return Err(E::Operand);
                    }
                    one(top | r | ((!(*v < 0 || *neg0)) as u32) << 23 | (*base as u32) << 16 | v.unsigned_abs() as u32)
                }
                MemOff::Reg { neg, rm, shift } => {
                    let sh = match shift {
                        None => 0,
                        Some((k, n)) => shift_imm(*k, if *k == Shift::Rrx { None } else { Some(ShAmt::Imm(*n)) })?,
                    };
                    one(top | 0x0200_0000 | r | ((!neg) as u32) << 23 | (*base as u32) << 16 | sh | *rm as u32)
                }
            }
        }
        "swp" | "swpb" => {
            let rt = reg(ops.first()).and_then(nopc)?;
            let rt2 = reg(ops.get(1)).and_then(nopc)?;
            let Some(Op::Mem { base, off: MemOff::None, wb: false, align: None }) = ops.get(2) else { return Err(E::Operand) };
            if ops.len() != 3 {
                return Err(E::Operand);
            }
            let rn = *base as u32;
            let bb = ((b == "swpb") as u32) << 22;
            one(c | 0x0100_0090 | bb | rn << 16 | rt << 12 | rt2)
        }
        "ldrex" | "ldrexb" | "ldrexh" | "ldrexd" => {
            let op = match b {
                "ldrex" => 0x0190_0F9F,
                "ldrexb" => 0x01D0_0F9F,
                "ldrexh" => 0x01F0_0F9F,
                _ => 0x01B0_0F9F,
            };
            let rt = reg(ops.first())?;
            let mi = if b == "ldrexd" {
                match ops.get(1) {
                    Some(Op::Reg(r2)) => {
                        if *r2 as u32 != rt + 1 || rt & 1 == 1 || rt == 14 {
                            return Err(E::Operand);
                        }
                        2
                    }
                    _ => 1,
                }
            } else {
                1
            };
            let Some(Op::Mem { base, off, wb: false, align: None }) = ops.get(mi) else { return Err(E::Operand) };
            if !matches!(off, MemOff::None | MemOff::Imm { v: 0, neg0: false }) || ops.len() != mi + 1 {
                return Err(E::Operand);
            }
            one(c | op | (*base as u32) << 16 | rt << 12)
        }
        "strex" | "strexb" | "strexh" | "strexd" => {
            let op = match b {
                "strex" => 0x0180_0F90,
                "strexb" => 0x01C0_0F90,
                "strexh" => 0x01E0_0F90,
                _ => 0x01A0_0F90,
            };
            let rd = reg(ops.first())?;
            let rt = reg(ops.get(1))?;
            let mi = if b == "strexd" {
                match ops.get(2) {
                    Some(Op::Reg(r2)) => {
                        if *r2 as u32 != rt + 1 || rt & 1 == 1 || rt == 14 {
                            return Err(E::Operand);
                        }
                        3
                    }
                    _ => 2,
                }
            } else {
                2
            };
            let Some(Op::Mem { base, off, wb: false, align: None }) = ops.get(mi) else { return Err(E::Operand) };
            if !matches!(off, MemOff::None | MemOff::Imm { v: 0, neg0: false }) || ops.len() != mi + 1 {
                return Err(E::Operand);
            }
            one(c | op | (*base as u32) << 16 | rd << 12 | rt)
        }
        "mcr" | "mrc" | "mcr2" | "mrc2" => {
            let two = b.ends_with('2');
            if two && mn.cond.is_some_and(|x| x != 14) {
                return Err(E::Mnemonic);
            }
            let cc = if two { 0xF000_0000 } else { c };
            let cp = coproc(ops.first())?;
            let opc1 = imm_range(ops.get(1), 0, 7)?;
            let rt = match ops.get(2) {
                Some(Op::Ident(s)) if s == "apsr_nzcv" && b.starts_with("mrc") => 15,
                Some(Op::Reg(15)) if b.starts_with("mrc") => return Err(E::Operand),
                o => reg(o)?,
            };
            let crn = creg(ops.get(3))?;
            let crm = creg(ops.get(4))?;
            let opc2 = match ops.get(5) {
                None => 0,
                o => imm_range(o, 0, 7)?,
            };
            if ops.len() > 6 {
                return Err(E::Operand);
            }
            let l = (b.starts_with("mrc") as u32) << 20;
            one(cc | 0x0E00_0010 | opc1 << 21 | l | crn << 16 | rt << 12 | cp << 8 | opc2 << 5 | crm)
        }
        "mcrr" | "mrrc" | "mcrr2" | "mrrc2" => {
            let two = b.ends_with('2');
            if two && mn.cond.is_some_and(|x| x != 14) {
                return Err(E::Mnemonic);
            }
            let cc = if two { 0xF000_0000 } else { c };
            let cp = coproc(ops.first())?;
            let opc1 = imm_range(ops.get(1), 0, 15)?;
            let rt = reg(ops.get(2))?;
            let rt2 = reg(ops.get(3))?;
            let crm = creg(ops.get(4))?;
            if ops.len() != 5 {
                return Err(E::Operand);
            }
            if rt == 15 || rt2 == 15 {
                return Err(E::Feature);
            }
            let l = (b.starts_with("mrrc") as u32) << 20;
            one(cc | 0x0C40_0000 | l | rt2 << 16 | rt << 12 | cp << 8 | opc1 << 4 | crm)
        }
        "cdp" | "cdp2" => {
            let two = b == "cdp2";
            if two && mn.cond.is_some_and(|x| x != 14) {
                return Err(E::Mnemonic);
            }
            let cc = if two { 0xF000_0000 } else { c };
            let cp = coproc(ops.first())?;
            let opc1 = imm_range(ops.get(1), 0, 15)?;
            let crd = creg(ops.get(2))?;
            let crn = creg(ops.get(3))?;
            let crm = creg(ops.get(4))?;
            let opc2 = imm_range(ops.get(5), 0, 7)?;
            one(cc | 0x0E00_0000 | opc1 << 20 | crn << 16 | crd << 12 | cp << 8 | opc2 << 5 | crm)
        }
        "ldc" | "stc" | "ldcl" | "stcl" | "ldc2" | "stc2" | "ldc2l" | "stc2l" => {
            let two = b.contains('2');
            if two && mn.cond.is_some_and(|x| x != 14) {
                return Err(E::Mnemonic);
            }
            let cc = if two { 0xF000_0000 } else { c };
            let n = (b.ends_with('l') as u32) << 22;
            let l = (b.starts_with("ldc") as u32) << 20;
            let cp = coproc(ops.first())?;
            let crd = creg(ops.get(1))?;
            let Some(Op::Mem { base, off, wb, align: None }) = ops.get(2) else { return Err(E::Operand) };
            let rn = (*base as u32) << 16;
            let off8 = |v: i64, neg0: bool| -> AR<(u32, u32)> {
                if v % 4 != 0 || !(-1020..=1020).contains(&v) {
                    return Err(E::Operand);
                }
                Ok(((!(v < 0 || neg0)) as u32, (v.unsigned_abs() / 4) as u32))
            };
            let w = match (ops.get(3), off) {
                (None, MemOff::None) => cc | 0x0C00_0000 | 1 << 24 | 1 << 23 | (*wb as u32) << 21 | n | l | rn | crd << 12 | cp << 8,
                (None, MemOff::Imm { v, neg0 }) => {
                    let (u, i) = off8(*v, *neg0)?;
                    cc | 0x0C00_0000 | 1 << 24 | u << 23 | (*wb as u32) << 21 | n | l | rn | crd << 12 | cp << 8 | i
                }
                (Some(Op::Imm { v, neg0, .. }), MemOff::None) if !wb && ops.len() == 4 => {
                    let (u, i) = off8(*v, *neg0)?;
                    cc | 0x0C00_0000 | u << 23 | 1 << 21 | n | l | rn | crd << 12 | cp << 8 | i
                }
                (Some(Op::Option(o)), MemOff::None) if !wb && ops.len() == 4 && (0..=255).contains(o) => cc | 0x0C00_0000 | 1 << 23 | n | l | rn | crd << 12 | cp << 8 | *o as u32,
                _ => return Err(E::Operand),
            };
            if cp == 10 || cp == 11 {
                return Err(E::Operand);
            }
            one(w)
        }
        "smc" | "smi" => Err(E::Feature),
        "udf" => {
            if mn.cond.is_some_and(|x| x != 14) {
                return Err(E::Mnemonic);
            }
            let v = imm_range(ops.first(), 0, 0xFFFF)?;
            one(0xE7F0_00F0 | (v >> 4) << 8 | (v & 15))
        }
        "hvc" | "eret" => Err(E::Feature),
        "adr" => Err(E::Feature),
        "srsda" | "srsdb" | "srsia" | "srsib" | "srs" | "rfeda" | "rfedb" | "rfeia" | "rfeib" | "rfe" => srs_rfe(mn, ops),
        _ => Err(E::Mnemonic),
    }
}

fn srs_rfe(mn: &Mn, ops: &[Op]) -> AR<Vec<u32>> {
    if mn.cond.is_some_and(|x| x != 14) {
        return Err(E::Mnemonic);
    }
    let b = mn.base.as_str();
    let mode = match &b[3..] {
        "" | "ia" => (0, 1),
        "ib" => (1, 1),
        "da" => (0, 0),
        _ => (1, 0),
    };
    if b.starts_with("rfe") {
        let (rn, wb) = match ops {
            [Op::Reg(r)] => (*r as u32, 0),
            [Op::RegWb(r)] => (*r as u32, 1),
            _ => return Err(E::Operand),
        };
        Ok(vec![0xF810_0A00 | mode.0 << 24 | mode.1 << 23 | wb << 21 | rn << 16])
    } else {
        let (wb, m) = match ops {
            [Op::Reg(13), Op::Imm { v, .. }] => (0, *v),
            [Op::RegWb(13), Op::Imm { v, .. }] => (1, *v),
            [Op::Imm { v, .. }] => (0, *v),
            _ => return Err(E::Operand),
        };
        if !(0..=31).contains(&m) {
            return Err(E::Operand);
        }
        Ok(vec![0xF84D_0500 | mode.0 << 24 | mode.1 << 23 | wb << 21 | m as u32])
    }
}
