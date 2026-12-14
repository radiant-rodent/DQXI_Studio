//! ARM / Thumb assembler for code edits (RP3h): the pure Rust replacement for keystone 0.9.2 (LLVM's ARM asm parser),
//! byte-identical on every listing line of the game (`tools/parity_asm_corpus.py`).
//!
//! Scope = what the 3DS's ARM11 (ARMv6K + VFPv2) can run, plus the ARMv6T2 / VFPv3 ARM encodings
//! `check_armv6k` names, so an edit that uses them is still refused there with the same message:
//! - ARM state: every encoding keystone produces, except Advanced SIMD (NEON) and VFP registers d16-d31.
//! - Thumb state: the 16-bit Thumb-1 set and BL / BLX.
//!
//! Keystone also encodes Thumb-2 wide instructions, NEON and VFPv3-D32 registers; the ARM11 faults on all of them,
//! so they are refused here with [`AsmError::NotOn3ds`] (a deliberate difference, counted in the parity report).

mod arm;
mod expr;
mod ops;
mod thumb;

pub use ops::{Op, Shift};

/// Why a line did not assemble. `keystone_text` is the error text keystone gives for the same line.
#[derive(Clone, Debug, PartialEq)]
pub enum AsmError {
    /// KS_ERR_ASM_MNEMONICFAIL
    Mnemonic,
    /// KS_ERR_ASM_INVALIDOPERAND
    Operand,
    /// KS_ERR_ASM_MISSINGFEATURE
    Feature,
    /// LLVM's validation refused the instruction: keystone returns no bytes and no error
    Empty,
    /// keystone encodes it, but the 3DS (ARMv6K / VFPv2, Thumb-1) cannot run it
    NotOn3ds(String),
}

impl AsmError {
    pub fn keystone_text(&self) -> String {
        match self {
            AsmError::Mnemonic => "Invalid mnemonic (KS_ERR_ASM_MNEMONICFAIL)".into(),
            AsmError::Operand => "Invalid operand (KS_ERR_ASM_INVALIDOPERAND)".into(),
            AsmError::Feature => "Missing CPU feature (KS_ERR_ASM_MISSINGFEATURE)".into(),
            AsmError::Empty => "empty".into(),
            AsmError::NotOn3ds(why) => format!("the 3DS (ARMv6K, VFPv2, Thumb-1) cannot run this: {why}"),
        }
    }
}

pub type AR<T> = Result<T, AsmError>;

/// Condition codes by name (LLVM's table, with the hs / lo and cs / cc spellings).
pub fn cond_code(s: &str) -> Option<u32> {
    Some(match s {
        "eq" => 0,
        "ne" => 1,
        "hs" | "cs" => 2,
        "lo" | "cc" => 3,
        "mi" => 4,
        "pl" => 5,
        "vs" => 6,
        "vc" => 7,
        "hi" => 8,
        "ls" => 9,
        "ge" => 10,
        "lt" => 11,
        "gt" => 12,
        "le" => 13,
        "al" => 14,
        _ => return None,
    })
}

/// A mnemonic split as LLVM's `ARMAsmParser::splitMnemonic` does: base, condition, `s`, imod (cps), suffixes (".w", ".f32").
#[derive(Clone, Debug, Default)]
pub struct Mn {
    pub base: String,
    pub cond: Option<u32>,
    pub s: bool,
    pub imod: Option<u32>,
    pub suffixes: Vec<String>,
}

impl Mn {
    pub fn cc(&self) -> u32 {
        self.cond.unwrap_or(14)
    }
    pub fn has(&self, suffix: &str) -> bool {
        self.suffixes.iter().any(|s| s == suffix)
    }
}

pub fn split_mnemonic(name: &str, thumb: bool) -> Mn {
    let name = name.to_ascii_lowercase();
    let mut parts = name.split('.');
    let head = parts.next().unwrap_or("").to_string();
    let suffixes: Vec<String> = parts.map(|s| format!(".{s}")).collect();
    let mut m = head.clone();
    let mut out = Mn { suffixes, ..Default::default() };
    const NO_SPLIT: [&str; 31] = [
        "teq", "vceq", "svc", "mls", "smmls", "vcls", "vmls", "vnmls", "vacge", "vcge", "vclt", "vacgt", "vaclt", "vacle", "hlt", "vcgt",
        "vcle", "smlal", "umaal", "umlal", "vabal", "vmlal", "vpadal", "vqdmlal", "fmuls", "vmaxnm", "vminnm", "hvc", "vins", "vmovx", "bxns",
    ];
    if NO_SPLIT.contains(&m.as_str()) || m == "blxns" || m.starts_with("vsel") || m.starts_with("vcvt") && m.len() == 5 || m.starts_with("vrint") && m.len() == 6 {
        out.base = m;
        return out;
    }
    const CARRY_NO_COND: [&str; 11] = ["adcs", "bics", "movs", "muls", "smlals", "smulls", "umlals", "umulls", "lsls", "sbcs", "rscs"];
    if !CARRY_NO_COND.contains(&m.as_str()) && m.len() >= 3
        && let Some(c) = cond_code(&m[m.len() - 2..]) {
            m.truncate(m.len() - 2);
            out.cond = Some(c);
        }
    const S_WORDS: [&str; 27] = [
        "cps", "mls", "mrs", "smmls", "vabs", "vcls", "vmls", "vmrs", "vnmls", "vqabs", "vrecps", "vrsqrts", "srs", "flds", "fmrs", "fsqrts",
        "fsubs", "fsts", "fcpys", "fdivs", "fmuls", "fcmps", "fcmpzs", "vfms", "vfnms", "fconsts", "bxns",
    ];
    if m.ends_with('s') && !(S_WORDS.contains(&m.as_str()) || (m == "movs" && thumb)) {
        m.pop();
        out.s = true;
    }
    if m.starts_with("cps") && m.len() == 5 {
        match &m[3..] {
            "ie" => out.imod = Some(2),
            "id" => out.imod = Some(3),
            _ => {}
        }
        if out.imod.is_some() {
            m.truncate(3);
        }
    }
    out.base = m;
    out
}

/// Assemble one line at `addr` (ARM or Thumb state), as `keystone.Ks.asm(line, addr)` does.
pub fn assemble(line: &str, addr: u32, thumb: bool) -> AR<Vec<u8>> {
    let line = line.trim();
    if line.is_empty() {
        return Err(AsmError::Empty);
    }
    let (name, rest) = match line.find(|c: char| c.is_whitespace()) {
        Some(i) => (&line[..i], line[i..].trim()),
        None => (line, ""),
    };
    let mn = split_mnemonic(name, thumb);
    let ops = ops::parse_operands(rest)?;
    if thumb {
        thumb::encode(&mn, &ops, addr)
    } else {
        arm::encode(&mn, &ops, addr).map(|w| w.iter().flat_map(|x| x.to_le_bytes()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(line: &str, addr: u32, thumb: bool) -> String {
        match assemble(line, addr, thumb) {
            Ok(b) => b.iter().map(|x| format!("{x:02x}")).collect(),
            Err(e) => format!("!{}", e.keystone_text()),
        }
    }

    #[test]
    fn samples() {
        assert_eq!(hex("mov r0, r1", 0x300000, false), "0100a0e1");
        assert_eq!(hex("mov r0, #-1", 0x300000, false), "0000e0e3");
        assert_eq!(hex("bl #0x100000", 0x300000, false), "fefff7eb");
        assert_eq!(hex("push {r4, lr}", 0x300000, false), "10402de9");
        assert_eq!(hex("ldr r0, [r1, r2, lsl #2]!", 0x300000, false), "0201b1e7");
        assert_eq!(hex("vadd.f32 s0, s1, s2", 0x300000, false), "810a30ee");
        assert_eq!(hex("bl #0x100000", 0x100040, true), "fff7deff");
        assert_eq!(hex("addeqs r0, r1, r2", 0x300000, false), "!Invalid mnemonic (KS_ERR_ASM_MNEMONICFAIL)");
    }
}
