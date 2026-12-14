//! Operand parsing: one `Op` per top-level comma-separated item.

use super::expr;
use super::{AsmError, AR};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shift {
    Lsl,
    Lsr,
    Asr,
    Ror,
    Rrx,
}

impl Shift {
    pub fn code(self) -> u32 {
        match self {
            Shift::Lsl => 0,
            Shift::Lsr => 1,
            Shift::Asr => 2,
            Shift::Ror | Shift::Rrx => 3,
        }
    }
    fn parse(s: &str) -> Option<Shift> {
        Some(match s {
            "lsl" | "asl" => Shift::Lsl,
            "lsr" => Shift::Lsr,
            "asr" => Shift::Asr,
            "ror" => Shift::Ror,
            "rrx" => Shift::Rrx,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShAmt {
    Imm(i64),
    Reg(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub enum MemOff {
    None,
    Imm { v: i64, neg0: bool },
    Reg { neg: bool, rm: u8, shift: Option<(Shift, i64)> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LReg {
    R(u8),
    S(u8),
    D(u8),
    Q(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Reg(u8),
    /// `-r2` (a subtracted index register)
    RegNeg(u8),
    /// `r0!`
    RegWb(u8),
    SReg(u8),
    DReg(u8),
    QReg(u8),
    /// `d0[1]`
    DIdx(u8, u8),
    Imm { v: i64, neg0: bool, hash: bool },
    FImm(f64),
    Shift(Shift, Option<ShAmt>),
    Mem { base: u8, off: MemOff, wb: bool, align: Option<i64> },
    List { regs: Vec<LReg>, caret: bool },
    /// `{0xff}` (coprocessor option)
    Option(i64),
    /// `=value` (literal-pool load)
    Lit(i64),
    Ident(String),
}

/// Core register by name (r0-r15 and LLVM's aliases).
pub fn core_reg(s: &str) -> Option<u8> {
    let s = s.to_ascii_lowercase();
    Some(match s.as_str() {
        "sp" => 13,
        "lr" => 14,
        "pc" => 15,
        "ip" => 12,
        "fp" => 11,
        "sl" => 10,
        "sb" => 9,
        "a1" => 0,
        "a2" => 1,
        "a3" => 2,
        "a4" => 3,
        "v1" => 4,
        "v2" => 5,
        "v3" => 6,
        "v4" => 7,
        "v5" => 8,
        "v6" => 9,
        "v7" => 10,
        "v8" => 11,
        _ => {
            let n = s.strip_prefix('r')?;
            if n.is_empty() || n.len() > 2 || !n.bytes().all(|c| c.is_ascii_digit()) || (n.len() == 2 && n.starts_with('0')) {
                return None;
            }
            let v: u8 = n.parse().ok()?;
            if v > 15 {
                return None;
            }
            v
        }
    })
}

fn numbered(s: &str, prefix: char, max: u8) -> Option<u8> {
    let s = s.to_ascii_lowercase();
    let n = s.strip_prefix(prefix)?;
    if n.is_empty() || n.len() > 2 || !n.bytes().all(|c| c.is_ascii_digit()) || (n.len() == 2 && n.starts_with('0')) {
        return None;
    }
    let v: u8 = n.parse().ok()?;
    (v <= max).then_some(v)
}

fn list_reg(s: &str) -> Option<LReg> {
    let s = s.trim();
    if let Some(r) = core_reg(s) {
        return Some(LReg::R(r));
    }
    if let Some(r) = numbered(s, 's', 31) {
        return Some(LReg::S(r));
    }
    if let Some(r) = numbered(s, 'd', 31) {
        return Some(LReg::D(r));
    }
    numbered(s, 'q', 15).map(LReg::Q)
}

/// Splits at commas outside brackets / braces / parentheses.
fn split_top(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '[' | '{' | '(' => depth += 1,
            ']' | '}' | ')' => depth -= 1,
            _ => {}
        }
        if c == ',' && depth == 0 {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out.into_iter().map(|x| x.trim().to_string()).collect()
}

/// `#imm` / bare immediate text -> (value, negative zero)
fn imm_text(t: &str) -> AR<(i64, bool)> {
    let v = expr::eval(t)?;
    Ok((v, expr::is_neg_zero(t)))
}

fn is_float_text(t: &str) -> bool {
    let b = t.trim().trim_start_matches(['-', '+']);
    let lower = b.to_ascii_lowercase();
    if lower.starts_with("0x") || lower.starts_with("0b") || !b.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    lower.contains('.') || lower.contains('e')
}

fn parse_shift(t: &str) -> AR<Option<Op>> {
    let t = t.trim();
    let (word, rest) = match t.find(|c: char| c.is_whitespace() || c == '#') {
        Some(i) => (&t[..i], t[i..].trim()),
        None => (t, ""),
    };
    let Some(kind) = Shift::parse(&word.to_ascii_lowercase()) else { return Ok(None) };
    if kind == Shift::Rrx {
        if !rest.is_empty() {
            return Err(AsmError::Operand);
        }
        return Ok(Some(Op::Shift(kind, None)));
    }
    if rest.is_empty() {
        return Err(AsmError::Operand);
    }
    if let Some(r) = core_reg(rest) {
        return Ok(Some(Op::Shift(kind, Some(ShAmt::Reg(r)))));
    }
    let e = rest.strip_prefix('#').or_else(|| rest.strip_prefix('$')).unwrap_or(rest);
    Ok(Some(Op::Shift(kind, Some(ShAmt::Imm(expr::eval(e)?)))))
}

fn parse_mem(inner: &str, wb: bool) -> AR<Op> {
    let parts = split_top(inner);
    let mut first = parts[0].clone();
    let mut align = None;
    if let Some(i) = first.find(':') {
        align = Some(expr::eval(first[i + 1..].trim())?);
        first = first[..i].trim().to_string();
    }
    let base = core_reg(&first).ok_or(AsmError::Operand)?;
    let mut off = MemOff::None;
    let mut rest = &parts[1..];
    if let Some(p) = rest.first()
        && let Some(a) = p.strip_prefix(':') {
            align = Some(expr::eval(a.trim())?);
            rest = &rest[1..];
        }
    if let Some(p) = rest.first() {
        let p = p.trim();
        if let Some(t) = p.strip_prefix('#').or_else(|| p.strip_prefix('$')) {
            let (v, neg0) = imm_text(t)?;
            off = MemOff::Imm { v, neg0 };
            if rest.len() > 1 {
                return Err(AsmError::Operand);
            }
        } else {
            let (neg, r) = if let Some(r) = p.strip_prefix('-') { (true, r.trim()) } else if let Some(r) = p.strip_prefix('+') { (false, r.trim()) } else { (false, p) };
            let Some(rm) = core_reg(r) else {
                // a bare immediate offset
                let (v, neg0) = imm_text(p)?;
                off = MemOff::Imm { v, neg0 };
                if rest.len() > 1 {
                    return Err(AsmError::Operand);
                }
                return Ok(Op::Mem { base, off, wb, align });
            };
            let mut shift = None;
            if let Some(s) = rest.get(1) {
                match parse_shift(s)? {
                    Some(Op::Shift(k, amt)) => {
                        let n = match amt {
                            None => 0,
                            Some(ShAmt::Imm(n)) => n,
                            Some(ShAmt::Reg(_)) => return Err(AsmError::Operand),
                        };
                        shift = Some((k, n));
                    }
                    _ => return Err(AsmError::Operand),
                }
                if rest.len() > 2 {
                    return Err(AsmError::Operand);
                }
            }
            off = MemOff::Reg { neg, rm, shift };
        }
    }
    Ok(Op::Mem { base, off, wb, align })
}

fn parse_list(inner: &str, caret: bool) -> AR<Op> {
    let mut regs = vec![];
    if inner.trim().is_empty() {
        return Err(AsmError::Operand);
    }
    for item in inner.split(',') {
        let item = item.trim();
        if let Some((a, b)) = item.split_once('-') {
            let (a, b) = (list_reg(a).ok_or(AsmError::Operand)?, list_reg(b).ok_or(AsmError::Operand)?);
            match (a, b) {
                (LReg::R(x), LReg::R(y)) if x <= y => regs.extend((x..=y).map(LReg::R)),
                (LReg::S(x), LReg::S(y)) if x <= y => regs.extend((x..=y).map(LReg::S)),
                (LReg::D(x), LReg::D(y)) if x <= y => regs.extend((x..=y).map(LReg::D)),
                (LReg::Q(x), LReg::Q(y)) if x <= y => regs.extend((x..=y).map(LReg::Q)),
                _ => return Err(AsmError::Operand),
            }
        } else {
            regs.push(list_reg(item).ok_or(AsmError::Operand)?);
        }
    }
    Ok(Op::List { regs, caret })
}

fn parse_one(t: &str) -> AR<Op> {
    let t = t.trim();
    if t.is_empty() {
        return Err(AsmError::Operand);
    }
    if let Some(r) = t.strip_prefix('{') {
        let (inner, after) = r.split_once('}').ok_or(AsmError::Operand)?;
        let after = after.trim();
        let caret = match after {
            "" => false,
            "^" => true,
            _ => return Err(AsmError::Operand),
        };
        // `{0xff}`: a coprocessor option
        if !caret && !inner.trim().is_empty() && inner.trim().starts_with(|c: char| c.is_ascii_digit()) {
            return Ok(Op::Option(expr::eval(inner)?));
        }
        return parse_list(inner, caret);
    }
    if let Some(r) = t.strip_prefix('[') {
        let (inner, after) = r.rsplit_once(']').ok_or(AsmError::Operand)?;
        let wb = match after.trim() {
            "" => false,
            "!" => true,
            _ => return Err(AsmError::Operand),
        };
        return parse_mem(inner, wb);
    }
    if let Some(e) = t.strip_prefix('=') {
        return Ok(Op::Lit(expr::eval(e)?));
    }
    if let Some(e) = t.strip_prefix('#').or_else(|| t.strip_prefix('$')) {
        if is_float_text(e) {
            let v: f64 = e.trim().parse().map_err(|_| AsmError::Operand)?;
            return Ok(Op::FImm(v));
        }
        let (v, neg0) = imm_text(e)?;
        return Ok(Op::Imm { v, neg0, hash: true });
    }
    if let Some(r) = t.strip_prefix('-').and_then(|r| core_reg(r.trim())) {
        return Ok(Op::RegNeg(r));
    }
    if let Some(r) = t.strip_prefix('+').and_then(|r| core_reg(r.trim())) {
        return Ok(Op::Reg(r));
    }
    if let Some(s) = parse_shift(t)? {
        return Ok(s);
    }
    if let Some(r) = t.strip_suffix('!') {
        return core_reg(r.trim()).map(Op::RegWb).ok_or(AsmError::Operand);
    }
    if let Some(r) = core_reg(t) {
        return Ok(Op::Reg(r));
    }
    if let Some(r) = numbered(t, 's', 31) {
        return Ok(Op::SReg(r));
    }
    if let Some(r) = numbered(t, 'd', 31) {
        return Ok(Op::DReg(r));
    }
    if let Some(r) = numbered(t, 'q', 15) {
        return Ok(Op::QReg(r));
    }
    if let Some((d, idx)) = t.split_once('[') {
        let d = numbered(d.trim(), 'd', 31).ok_or(AsmError::Operand)?;
        let idx = idx.strip_suffix(']').ok_or(AsmError::Operand)?;
        let i = expr::eval(idx)?;
        if !(0..=7).contains(&i) {
            return Err(AsmError::Operand);
        }
        return Ok(Op::DIdx(d, i as u8));
    }
    if t.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '(' || c == '~' || c == '\'') {
        if is_float_text(t) {
            let v: f64 = t.parse().map_err(|_| AsmError::Operand)?;
            return Ok(Op::FImm(v));
        }
        let (v, neg0) = imm_text(t)?;
        return Ok(Op::Imm { v, neg0, hash: false });
    }
    if t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Ok(Op::Ident(t.to_ascii_lowercase()));
    }
    Err(AsmError::Operand)
}

pub fn parse_operands(rest: &str) -> AR<Vec<Op>> {
    if rest.trim().is_empty() {
        return Ok(vec![]);
    }
    split_top(rest).iter().map(|p| parse_one(p)).collect()
}
