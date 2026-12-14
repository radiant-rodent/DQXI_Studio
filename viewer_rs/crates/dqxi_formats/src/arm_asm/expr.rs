//! Integer expressions in operands (`#0x10`, `#1 << 4`, `#-(2*3)`), with LLVM's GNU operator precedence and 64-bit
//! wrapping arithmetic (MCExpr evaluation).

use super::{AsmError, AR};

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && (self.s[self.i] == b' ' || self.s[self.i] == b'\t') {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, t: &str) -> bool {
        self.ws();
        if self.s[self.i..].starts_with(t.as_bytes()) {
            self.i += t.len();
            true
        } else {
            false
        }
    }

    fn number(&mut self) -> AR<i64> {
        self.ws();
        let s = self.s;
        let start = self.i;
        if s.get(self.i) == Some(&b'\'') {
            // 'c'
            if self.i + 2 < s.len() && s[self.i + 2] == b'\'' {
                self.i += 3;
                return Ok(s[start + 1] as i64);
            }
            return Err(AsmError::Operand);
        }
        let (radix, skip) = if s[self.i..].len() >= 2 && s[self.i] == b'0' && (s[self.i + 1] | 0x20) == b'x' {
            (16, 2)
        } else if s[self.i..].len() >= 2 && s[self.i] == b'0' && (s[self.i + 1] | 0x20) == b'b' && s.get(self.i + 2).is_some_and(|c| *c == b'0' || *c == b'1') {
            (2, 2)
        } else if s[self.i] == b'0' && s.get(self.i + 1).is_some_and(|c| c.is_ascii_digit()) {
            (8, 1)
        } else {
            (10, 0)
        };
        self.i += skip;
        let ds = self.i;
        while self.i < s.len() && (s[self.i] as char).is_digit(radix) {
            self.i += 1;
        }
        if self.i == ds {
            return Err(AsmError::Operand);
        }
        // a digit or letter right after the number (`12abc`, `0x1g`) is not a number
        if self.i < s.len() && (s[self.i].is_ascii_alphanumeric() || s[self.i] == b'_' || s[self.i] == b'.') {
            return Err(AsmError::Operand);
        }
        let text = std::str::from_utf8(&s[ds..self.i]).unwrap();
        u64::from_str_radix(text, radix).map(|v| v as i64).map_err(|_| AsmError::Operand)
    }

    fn primary(&mut self) -> AR<i64> {
        match self.peek() {
            Some(b'(') => {
                self.i += 1;
                let v = self.expr(0)?;
                if !self.eat(")") {
                    return Err(AsmError::Operand);
                }
                Ok(v)
            }
            Some(b'-') => {
                self.i += 1;
                Ok(self.primary()?.wrapping_neg())
            }
            Some(b'+') => {
                self.i += 1;
                self.primary()
            }
            Some(b'~') => {
                self.i += 1;
                Ok(!self.primary()?)
            }
            Some(b'!') => {
                self.i += 1;
                Ok((self.primary()? == 0) as i64)
            }
            Some(c) if c.is_ascii_digit() || c == b'\'' => self.number(),
            _ => Err(AsmError::Operand),
        }
    }

    /// the next binary operator and its GNU precedence
    fn binop(&mut self) -> Option<(&'static str, u8)> {
        self.ws();
        const OPS: [(&str, u8); 18] = [
            ("||", 1),
            ("&&", 2),
            ("==", 3),
            ("!=", 3),
            ("<>", 3),
            ("<=", 3),
            (">=", 3),
            ("<<", 6),
            (">>", 6),
            ("<", 3),
            (">", 3),
            ("+", 4),
            ("-", 4),
            ("|", 5),
            ("^", 5),
            ("&", 5),
            ("*", 6),
            ("/", 6),
        ];
        for (t, p) in OPS {
            if self.s[self.i..].starts_with(t.as_bytes()) {
                return Some((t, p));
            }
        }
        if self.s[self.i..].starts_with(b"%") {
            return Some(("%", 6));
        }
        None
    }

    fn expr(&mut self, min: u8) -> AR<i64> {
        let mut lhs = self.primary()?;
        while let Some((op, prec)) = self.binop() {
            if prec <= min {
                break;
            }
            self.i += op.len();
            let rhs = self.expr(prec)?;
            lhs = match op {
                "||" => ((lhs != 0) || (rhs != 0)) as i64,
                "&&" => ((lhs != 0) && (rhs != 0)) as i64,
                "==" => (lhs == rhs) as i64,
                "!=" | "<>" => (lhs != rhs) as i64,
                "<=" => (lhs <= rhs) as i64,
                ">=" => (lhs >= rhs) as i64,
                "<" => (lhs < rhs) as i64,
                ">" => (lhs > rhs) as i64,
                "<<" => lhs.wrapping_shl(rhs as u32),
                ">>" => lhs.wrapping_shr(rhs as u32),
                "+" => lhs.wrapping_add(rhs),
                "-" => lhs.wrapping_sub(rhs),
                "|" => lhs | rhs,
                "^" => lhs ^ rhs,
                "&" => lhs & rhs,
                "*" => lhs.wrapping_mul(rhs),
                "/" => {
                    if rhs == 0 {
                        return Err(AsmError::Operand);
                    }
                    lhs.wrapping_div(rhs)
                }
                _ => {
                    if rhs == 0 {
                        return Err(AsmError::Operand);
                    }
                    lhs.wrapping_rem(rhs)
                }
            };
        }
        Ok(lhs)
    }
}

/// Evaluates the whole text as one expression.
pub fn eval(text: &str) -> AR<i64> {
    let mut p = P { s: text.as_bytes(), i: 0 };
    let v = p.expr(0)?;
    p.ws();
    if p.i != p.s.len() {
        return Err(AsmError::Operand);
    }
    Ok(v)
}

/// True when the expression text starts with a minus sign and its value is 0 (`#-0`: the U bit stays clear).
pub fn is_neg_zero(text: &str) -> bool {
    text.trim_start().starts_with('-') && eval(text).ok() == Some(0)
}
