//! The game code as reassemblable GNU ARM assembly: port of `tools/disasm.py` (capstone 5, the same C
//! engine the Python binding wraps; `asm/start.s`, `init.s`, `text/`, `rodata/`, `data/`, `bss.s`).

use crate::paths::Shown;
use crate::extract::{mkdirs, write_text};
use capstone::arch::arm::ArchMode;
use capstone::prelude::*;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;

const TEXT_START: u32 = 0x0010_0000;
const TEXT_END: u32 = 0x0072_403C;
const TEXT_SIZE: usize = (TEXT_END - TEXT_START) as usize;
const RODATA_START: u32 = 0x0072_5000;
const RODATA_END: u32 = 0x0079_AA18;
const DATA_START: u32 = 0x0079_B000;
const DATA_END: u32 = 0x007C_2D24;
const BSS_SIZE: u32 = 0x0083_9BC0 - 0x007C_3000;
const TOTAL: usize = 7_090_176;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Arm,
    Thumb,
}

fn u32le(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn modes_and_pools(data: &[u8]) -> (HashMap<u32, Mode>, HashSet<u32>) {
    let mut modes = HashMap::new();
    let mut pools = HashSet::new();
    let mut off = 0x625000;
    while off < 0x6C2D24 - 3 {
        let val = u32le(data, off);
        let addr = val & !1;
        if (TEXT_START..TEXT_END).contains(&addr) {
            modes.insert(addr, if val & 1 != 0 { Mode::Thumb } else { Mode::Arm });
        }
        off += 4;
    }
    modes.insert(0x0010_0000, Mode::Arm);
    modes.insert(0x0010_0024, Mode::Arm);
    modes.insert(0x0010_0048, Mode::Arm);
    modes.insert(0x0010_0050, Mode::Thumb);
    let text = &data[..TEXT_SIZE];
    let mut off = 0;
    while off + 3 < text.len() {
        let w = u32le(text, off);
        let pc = TEXT_START as i64 + off as i64;
        if w & 0xFE00_0000 == 0xFA00_0000 {
            let mut imm24 = (w & 0x00FF_FFFF) as i64;
            if imm24 & 0x0080_0000 != 0 {
                imm24 -= 0x0100_0000;
            }
            let h = ((w >> 24) & 1) as i64;
            let target = pc + 8 + (imm24 << 2) + (h << 1);
            if (TEXT_START as i64..TEXT_END as i64).contains(&target) {
                modes.insert(target as u32, Mode::Thumb);
            }
        }
        if w & 0x0F7F_0000 == 0x059F_0000 {
            let imm12 = (w & 0xFFF) as i64;
            let target = if (w >> 23) & 1 != 0 { pc + 8 + imm12 } else { pc + 8 - imm12 };
            if (TEXT_START as i64..TEXT_END as i64).contains(&target) {
                pools.insert(target as u32);
            }
        }
        off += 4;
    }
    pools.insert(0x0010_0040);
    pools.insert(0x0010_0044);
    (modes, pools)
}

struct Engines {
    arm: Capstone,
    thumb: Capstone,
}

impl Engines {
    fn new() -> Result<Engines, String> {
        let arm = Capstone::new().arm().mode(ArchMode::Arm).build().map_err(|e| e.to_string())?;
        let thumb = Capstone::new().arm().mode(ArchMode::Thumb).build().map_err(|e| e.to_string())?;
        Ok(Engines { arm, thumb })
    }
}

/// The first instruction of `code` at `addr`: (size, "mnemonic padded to 8" + " " + operands).
fn first(cs: &Capstone, code: &[u8], addr: u32) -> Option<(usize, String)> {
    let insns = cs.disasm_count(code, addr as u64, 1).ok()?;
    let i = insns.iter().next()?;
    Some((i.len(), format!("{:<8} {}", i.mnemonic().unwrap_or(""), i.op_str().unwrap_or(""))))
}

fn text_slice(s: &[u8], start: u32, modes: &HashMap<u32, Mode>, pools: &HashSet<u32>, cs: &Engines, lines: &mut Vec<String>) {
    let mut off = 0usize;
    let mut pc = start;
    let n = s.len();
    let mut mode = modes.get(&pc).copied().unwrap_or(Mode::Arm);
    let push_mode = |lines: &mut Vec<String>, m: Mode| {
        if m == Mode::Thumb {
            lines.push("    .thumb".into());
            lines.push("    .thumb_func".into());
        } else {
            lines.push("    .arm".into());
        }
    };
    while off < n {
        let addr = pc;
        if let Some(&m) = modes.get(&addr)
            && m != mode {
                mode = m;
                push_mode(lines, mode);
            }
        if pools.contains(&addr) && off + 4 <= n {
            lines.push(format!("    /* 0x{addr:08X}: {} */  .word   0x{:08X}", hex(&s[off..off + 4]), u32le(s, off)));
            off += 4;
            pc += 4;
            continue;
        }
        let chunk = &s[off..(off + 4).min(n)];
        if mode == Mode::Arm {
            if chunk.len() < 4 {
                for &b in chunk {
                    lines.push(format!("    /* 0x{pc:08X}: {b:02x} */  .byte   0x{b:02X}"));
                    pc += 1;
                }
                break;
            }
            if chunk == [0x01, 0xc0, 0x8f, 0xe2] && off + 8 <= n && s[off + 4..off + 8] == [0x1c, 0xff, 0x2f, 0xe1] {
                lines.push(format!("    /* 0x{addr:08X}: 01c08fe2 */  add     ip, pc, #1"));
                lines.push(format!("    /* 0x{:08X}: 1cff2fe1 */  bx      ip", addr + 4));
                off += 8;
                pc += 8;
                mode = Mode::Thumb;
                push_mode(lines, mode);
                continue;
            }
            if let Some((size, text)) = first(&cs.arm, chunk, addr) {
                lines.push(format!("    /* 0x{addr:08X}: {} */  {text}", hex(chunk)));
                off += size;
                pc += size as u32;
            } else if let Some((size, text)) = first(&cs.thumb, chunk, addr) {
                mode = Mode::Thumb;
                push_mode(lines, mode);
                lines.push(format!("    /* 0x{addr:08X}: {} */  {text}", hex(&s[off..off + size])));
                off += size;
                pc += size as u32;
            } else {
                lines.push(format!("    /* 0x{addr:08X}: {} */  .word   0x{:08X}", hex(chunk), u32le(chunk, 0)));
                off += 4;
                pc += 4;
            }
        } else {
            if chunk.len() < 2 {
                for &b in chunk {
                    lines.push(format!("    /* 0x{pc:08X}: {b:02x} */  .byte   0x{b:02X}"));
                    pc += 1;
                }
                break;
            }
            if let Some((size, text)) = first(&cs.thumb, chunk, addr) {
                lines.push(format!("    /* 0x{addr:08X}: {} */  {text}", hex(&s[off..off + size])));
                off += size;
                pc += size as u32;
                continue;
            }
            if addr % 4 == 0 && chunk.len() >= 4
                && let Some((size, text)) = first(&cs.arm, chunk, addr) {
                    mode = Mode::Arm;
                    push_mode(lines, mode);
                    lines.push(format!("    /* 0x{addr:08X}: {} */  {text}", hex(chunk)));
                    off += size;
                    pc += size as u32;
                    continue;
                }
            let c2 = &s[off..off + 2];
            lines.push(format!("    /* 0x{addr:08X}: {} */  .short  0x{:04X}", hex(c2), u16::from_le_bytes([c2[0], c2[1]])));
            off += 2;
            pc += 2;
        }
    }
}

fn data_section(raw: &[u8], base: u32, section: &str) -> String {
    let mut lines = vec!["    .syntax unified".to_string(), format!("    .section {section}"), "    .balign 4".into(), String::new()];
    let mut off = 0;
    while off < raw.len() {
        let addr = base + off as u32;
        let rem = raw.len() - off;
        if rem >= 4 {
            lines.push(format!("    /* 0x{addr:08X}: {} */  .word   0x{:08X}", hex(&raw[off..off + 4]), u32le(raw, off)));
            off += 4;
        } else if rem >= 2 {
            lines.push(format!("    /* 0x{addr:08X}: {} */  .short  0x{:04X}", hex(&raw[off..off + 2]), u16::from_le_bytes([raw[off], raw[off + 1]])));
            off += 2;
        } else {
            lines.push(format!("    /* 0x{addr:08X}: {:02x} */  .byte   0x{:02X}", raw[off], raw[off]));
            off += 1;
        }
    }
    lines.join("\n") + "\n"
}

fn header(section: &str, sym: &str) -> Vec<String> {
    vec![
        "    .syntax unified".into(),
        "    .arm".into(),
        format!("    .section {section}, \"ax\", %progbits"),
        format!("    .global {sym}"),
        format!("    .type {sym}, %function"),
        format!("{sym}:"),
    ]
}

/// `disasm.py [input_bin] [output_asm_dir]`.
pub fn disassemble(input: &Path, out: &Path, log: &(dyn Fn(String) + Sync)) -> io::Result<()> {
    use rayon::prelude::*;
    let data = std::fs::read(input)?;
    if data.len() < TOTAL {
        return Err(io::Error::other(format!("input file '{}' is {} bytes, expected at least {TOTAL}.", input.shown(), data.len())));
    }
    for d in ["text", "rodata", "data"] {
        mkdirs(&out.join(d))?;
    }
    log(format!("Loaded '{}' ({} bytes)", input.file_name().unwrap_or_default().to_string_lossy(), data.len()));
    let (modes, pools) = modes_and_pools(&data);
    log(format!("  Identified {} symbol entry modes, {} literal pool references.", modes.len(), pools.len()));
    let err = |e: String| io::Error::other(e);

    let cs = Engines::new().map_err(err)?;
    for (file, sect, sym, a, b, start) in
        [("start.s", ".text.startup", "_start", 0x0usize, 0x24usize, TEXT_START), ("init.s", ".text.init", "InitBss", 0x24, 0x48, 0x0010_0024)]
    {
        let mut lines = header(sect, sym);
        text_slice(&data[a..b], start, &modes, &pools, &cs, &mut lines);
        write_text(&out.join(file), &(lines.join("\n") + "\n"))?;
    }

    // .text slices of 256 KB, disassembled in parallel (each slice restarts its mode tracking)
    let mut slices = vec![];
    let mut cur = 0x0010_0048u32;
    while cur < TEXT_END {
        let mut end = (cur + 0x40000).min(TEXT_END);
        if end != TEXT_END {
            end = end / 4 * 4;
        }
        slices.push((cur, end));
        cur = end;
    }
    slices.par_iter().try_for_each(|&(a, b)| -> io::Result<()> {
        let cs = Engines::new().map_err(err)?;
        let mut lines = vec![
            format!("    /* Section: .text, Range: 0x{a:08X} - 0x{b:08X} */"),
            "    .syntax unified".into(),
            "    .section .text".into(),
            "    .balign 4".into(),
            String::new(),
            format!("loc_{a:08X}:"),
        ];
        text_slice(&data[(a - TEXT_START) as usize..(b - TEXT_START) as usize], a, &modes, &pools, &cs, &mut lines);
        write_text(&out.join("text").join(format!("text_{a:08X}.s")), &(lines.join("\n") + "\n"))
    })?;
    log(format!("Generated {} modular .text files", slices.len()));

    for (dir, sect, start, end, file_off, step) in
        [("rodata", ".rodata", RODATA_START, RODATA_END, 0x625000usize, 0x20000u32), ("data", ".data", DATA_START, DATA_END, 0x69B000, 0x10000)]
    {
        let mut cur = start;
        let mut n = 0;
        while cur < end {
            let e = (cur + step).min(end);
            let raw = &data[file_off + (cur - start) as usize..file_off + (e - start) as usize];
            write_text(&out.join(dir).join(format!("{dir}_{cur:08X}.s")), &data_section(raw, cur, sect))?;
            n += 1;
            cur = e;
        }
        log(format!("Generated {n} modular {sect} files"));
    }
    let bss = format!(
        "    /* Section: .bss (NOLOAD in RAM) */\n    .section .bss\n    .balign 4\n    .global __bss_start__\n    .global __bss_end__\n    .space 0x{BSS_SIZE:06X}  /* {} bytes */\n",
        group(BSS_SIZE)
    );
    write_text(&out.join("bss.s"), &bss)?;
    log("Disassembly complete successfully!".into());
    Ok(())
}

/// `f"{n:,}"`
fn group(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}
