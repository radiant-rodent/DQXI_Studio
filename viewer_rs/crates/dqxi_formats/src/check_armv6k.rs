//! Refuse native code that a real 3DS cannot execute (ARMv6K / VFPv2 only):
//! port of `tools/check_armv6k.py`.

use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

use crate::tools::ToolOut;

pub const BASE: u32 = 0x0010_0000;
pub const TEXT_START: u32 = 0x0010_0000;
pub const TEXT_END: u32 = 0x0072_5000;

/// `(name, mask, value)` for ARM instructions (cond != 0xF) that ARMv6K / VFPv2 cannot run.
pub const PATTERNS: [(&str, u32, u32); 10] = [
    ("vmov.f32/f64 #imm (VFPv3)", 0x0FB0_0EF0, 0x0EB0_0A00),
    ("movw (ARMv6T2)", 0x0FF0_0000, 0x0300_0000),
    ("movt (ARMv6T2)", 0x0FF0_0000, 0x0340_0000),
    ("ubfx/sbfx (ARMv6T2)", 0x0FA0_0070, 0x07A0_0050),
    ("bfi/bfc (ARMv6T2)", 0x0FE0_0070, 0x07C0_0010),
    ("sdiv/udiv (ARMv7VE)", 0x0FD0_F0F0, 0x0710_F010),
    ("mls (ARMv6T2)", 0x0FF0_00F0, 0x0060_0090),
    ("rbit (ARMv6T2)", 0x0FFF_0FF0, 0x06FF_0F30),
    ("ldrd/strd w/ T (ARMv6T2)", 0x0F20_00F0, 0x0020_00B0),
    ("vcvt fixed (VFPv3)", 0x0FBA_0E50, 0x0EBA_0A40),
];

#[derive(Clone, Debug, Serialize)]
pub struct Hit {
    pub address: u32,
    pub word: u32,
    pub name: String,
    pub data: bool,
    pub allowed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct CheckResult {
    pub ok: bool,
    pub hits: Vec<Hit>,
    pub changed_words: usize,
    pub scanned_bytes: usize,
}

#[derive(Serialize)]
struct JsonOutput<'a> {
    ok: bool,
    hits: &'a [Hit],
    changed_words: usize,
    scanned_bytes: usize,
    original: &'a str,
    patched: &'a str,
}

/// Guest addresses that a PC-relative `ldr` or `vldr` loads from (ARM literal pools).
pub fn literal_words(code: &[u8]) -> HashSet<u32> {
    let mut out = HashSet::new();
    let end = code.len().min((TEXT_END - BASE) as usize);
    let mut off = 0usize;
    while off + 3 < end {
        let w = u32::from_le_bytes(code[off..off + 4].try_into().unwrap());
        if (w & 0x0F5F_0000) == 0x051F_0000 {
            let rd = (w >> 12) & 0xF;
            if rd != 15 {
                let imm = (w & 0xFFF) as i64;
                let delta = if (w & 0x0080_0000) != 0 { imm } else { -imm };
                let addr = BASE as i64 + off as i64 + 8 + delta;
                if addr >= 0 && addr <= u32::MAX as i64 {
                    out.insert(addr as u32);
                }
            }
        }
        // vldr s0/d0, [pc, #n]: a decimal number, and 200.0 reads like a movt
        if (w & 0x0F3F_0E00) == 0x0D1F_0A00 && (w >> 28) != 0xF {
            let imm = ((w & 0xFF) * 4) as i64;
            let addr = BASE as i64 + off as i64 + 8 + if (w & 0x0080_0000) != 0 { imm } else { -imm };
            let words = if (w & 0x100) != 0 { 2 } else { 1 };
            out.extend((0..words).filter_map(|i| u32::try_from(addr + i * 4).ok()));
        }
        off += 4;
    }
    out
}

/// Compare two decompressed executables and return every forbidden changed word.
pub fn check_code(original: &[u8], patched: &[u8], include_data: bool) -> Result<CheckResult, String> {
    if original.len() != patched.len() {
        return Err(format!("code images differ in length: {} vs {}", original.len(), patched.len()));
    }
    let literals = if include_data { HashSet::new() } else { literal_words(patched) };
    let mut hits = Vec::new();
    let mut changed = 0usize;
    let start = (TEXT_START - BASE) as usize;
    let end = patched.len().min((TEXT_END - BASE) as usize);
    let mut off = start;
    while off + 3 < end {
        let w_new = u32::from_le_bytes(patched[off..off + 4].try_into().unwrap());
        let w_old = u32::from_le_bytes(original[off..off + 4].try_into().unwrap());
        off += 4;
        if w_new == w_old {
            continue;
        }
        changed += 1;
        let guest = BASE + (off - 4) as u32;
        if literals.contains(&guest) {
            hits.push(Hit {
                address: guest,
                word: w_new,
                name: "literal pool (data)".into(),
                data: true,
                allowed: include_data,
            });
            continue;
        }
        if (w_new >> 28) == 0xF {
            continue;
        }
        for &(name, mask, value) in &PATTERNS {
            if (w_new & mask) == value {
                hits.push(Hit {
                    address: guest,
                    word: w_new,
                    name: name.into(),
                    data: false,
                    allowed: false,
                });
                break;
            }
        }
    }
    let ok = !hits.iter().any(|h| !h.data);
    Ok(CheckResult {
        ok,
        hits,
        changed_words: changed,
        scanned_bytes: end.saturating_sub(start),
    })
}

pub fn format_hits(result: &CheckResult) -> String {
    result
        .hits
        .iter()
        .map(|h| {
            let mark = if h.data { "data, skipped" } else { "FORBIDDEN" };
            format!("  0x{:08X}  {:08X}  {}  ({mark})", h.address, h.word, h.name)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// CLI entrypoint matching `python tools/check_armv6k.py [ORIG] [PATCHED] [--json] [--include-data]`.
pub fn run_cli(root: &Path, args: &[String]) -> ToolOut {
    let mut as_json = false;
    let mut include_data = false;
    let mut pos: Vec<String> = Vec::new();
    for a in args {
        match a.as_str() {
            "--json" => as_json = true,
            "--include-data" => include_data = true,
            s if s.starts_with('-') => {
                return ToolOut {
                    stdout: String::new(),
                    stderr: format!("usage: check_armv6k.py\ncheck_armv6k.py: error: unrecognized arguments: {s}\n"),
                    code: 2,
                };
            }
            _ => pos.push(a.clone()),
        }
    }
    if pos.len() > 2 {
        return ToolOut {
            stdout: String::new(),
            stderr: format!("usage: check_armv6k.py\ncheck_armv6k.py: error: unrecognized arguments: {}\n", pos[2..].join(" ")),
            code: 2,
        };
    }
    let orig_str = pos
        .first()
        .cloned()
        .unwrap_or_else(|| root.join("original").join("exefs").join("code.decompressed.bin").to_string_lossy().into_owned());
    let patched_str = pos
        .get(1)
        .cloned()
        .unwrap_or_else(|| root.join("mod").join("code").join("code.bin").to_string_lossy().into_owned());

    let orig_path = Path::new(&orig_str);
    let patched_path = Path::new(&patched_str);
    let orig_path = if orig_path.is_absolute() { orig_path.to_path_buf() } else { root.join(orig_path) };
    let patched_path = if patched_path.is_absolute() { patched_path.to_path_buf() } else { root.join(patched_path) };

    let orig_bytes = match std::fs::read(&orig_path) {
        Ok(b) => b,
        Err(e) => return ToolOut { stdout: String::new(), stderr: format!("ERROR: {e}\n"), code: 2 },
    };
    let patched_bytes = match std::fs::read(&patched_path) {
        Ok(b) => b,
        Err(e) => return ToolOut { stdout: String::new(), stderr: format!("ERROR: {e}\n"), code: 2 },
    };
    let result = match check_code(&orig_bytes, &patched_bytes, include_data) {
        Ok(r) => r,
        Err(e) => return ToolOut { stdout: String::new(), stderr: format!("ERROR: {e}\n"), code: 2 },
    };

    let stdout = if as_json {
        let out = JsonOutput {
            ok: result.ok,
            hits: &result.hits,
            changed_words: result.changed_words,
            scanned_bytes: result.scanned_bytes,
            original: &orig_str,
            patched: &patched_str,
        };
        format!("{}\n", serde_json::to_string_pretty(&out).unwrap())
    } else {
        let mut lines = Vec::new();
        let real = result.hits.iter().filter(|h| !h.data).count();
        lines.push(format!(
            "ARMv6K/VFPv2 check: {} changed words in 0x{TEXT_START:X}-0x{TEXT_END:X}",
            result.changed_words
        ));
        if !result.hits.is_empty() {
            lines.push(format_hits(&result));
        }
        if real > 0 {
            lines.push(format!("{real} changed instruction(s) a real 3DS/2DS cannot execute"));
            lines.push(
                "Replace them with ARMv6K/VFPv2 code (no movw/movt, ubfx/sbfx/bfi/bfc, sdiv/udiv, mls, rbit, VFP immediates or fixed-point vcvt)."
                    .into(),
            );
        } else {
            lines.push("OK: every changed instruction is ARMv6K/VFPv2-safe.".into());
        }
        format!("{}\n", lines.join("\n"))
    };
    ToolOut { stdout, stderr: String::new(), code: if result.ok { 0 } else { 1 } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_vfpv3_and_armv6t2_and_skips_literal_pool() {
        let orig = vec![0u8; 32];
        let mut patched = orig.clone();
        // 0x100000: movw r0, #1 -> 0xE3000001 (forbidden)
        patched[0..4].copy_from_slice(&0xE300_0001u32.to_le_bytes());
        // 0x100004: ldr r0, [pc, #0] -> loads literal at 0x10000C (0xE59F0000)
        patched[4..8].copy_from_slice(&0xE59F_0000u32.to_le_bytes());
        // 0x10000C: literal word that happens to look like movw
        patched[12..16].copy_from_slice(&0xE300_0002u32.to_le_bytes());

        let r = check_code(&orig, &patched, false).unwrap();
        assert!(!r.ok);
        assert_eq!(r.changed_words, 3);
        assert_eq!(r.hits.len(), 2);
        assert_eq!(r.hits[0].address, 0x100000);
        assert!(!r.hits[0].data);
        assert_eq!(r.hits[1].address, 0x10000C);
        assert!(r.hits[1].data);
    }

    /// 200.0 and -200.0 next to the code that loads them are no movt.
    #[test]
    fn decimal_numbers_are_no_instructions() {
        let orig = vec![0u8; 32];
        let mut patched = orig.clone();
        let mut put = |at: usize, w: u32| patched[at..at + 4].copy_from_slice(&w.to_le_bytes());
        put(0, 0xED9F_0A02); // vldr s0, [pc, #8]
        put(4, 0xEDDF_1A02); // vldr s3, [pc, #8]
        put(16, 200f32.to_bits());
        put(20, (-200f32).to_bits());
        assert!(check_code(&orig, &patched, false).unwrap().ok);
        // the same word that nothing loads is still refused
        patched[24..28].copy_from_slice(&200f32.to_bits().to_le_bytes());
        let r = check_code(&orig, &patched, false).unwrap();
        assert_eq!(r.hits.iter().filter(|h| !h.data).map(|h| h.address).collect::<Vec<_>>(), [BASE + 24]);
    }

    #[test]
    fn clean_armv6k_passes() {
        let orig = vec![0u8; 16];
        let mut patched = orig.clone();
        // nop (0xE320F000)
        patched[0..4].copy_from_slice(&0xE320_F000u32.to_le_bytes());
        let r = check_code(&orig, &patched, false).unwrap();
        assert!(r.ok);
        assert_eq!(r.changed_words, 1);
        assert!(r.hits.is_empty());
    }
}
