//! Save extension (room in the save for thousands of new items and chests): port of `tools/save_ext.py`.
//! The stubs are encoded by a small ARM encoder for exactly the instruction forms they use (the Python tool
//! assembles the same text with keystone); the "nothing reads X in between" check uses capstone's register
//! access, like Python.

use crate::codebin::BASE;
use std::collections::HashMap;

const PARTY_IN_OBJ: u32 = 0x24A98;
pub const TREASURE_CAPACITY: u32 = 0xF8 * 8;
const TREASURE_OLD_BITS: u32 = 800;
const EXT_START: u32 = 0x4F18;
const EXT_SIZE: u32 = 0x500;
/// bits per array: item rows the save can track
pub const CAPACITY: u32 = 0x200 * 8;
const OLD_BITS: u32 = 2880;

fn old(arr: &str) -> u32 {
    match arr {
        "obtained" => 0x4B30,
        "forged" => 0x5830,
        _ => 0x5418,
    }
}
fn new(arr: &str) -> u32 {
    match arr {
        "obtained" => 0x4F20,
        "forged" => 0x5120,
        _ => 0x5320,
    }
}

const SITES: &[(u32, u32, &str, &str)] = &[
    (0x18EA38, 0x18EA3C, "obtained", "party"),
    (0x1925C0, 0x1925C8, "obtained", "party"),
    (0x2C3980, 0x2C3988, "obtained", "party"),
    (0x2C3A50, 0x2C3A58, "obtained", "party"),
    (0x35F41C, 0x35F420, "obtained", "party"),
    (0x35F594, 0x35F598, "obtained", "party"),
    (0x5B0B3C, 0x5B0B40, "obtained", "obj"),
    (0x5B16EC, 0x5B1700, "obtained", "party"),
    (0x5B1808, 0x5B181C, "obtained", "party"),
    (0x5B18A8, 0x5B18AC, "obtained", "party"),
    (0x5B1930, 0x5B1934, "obtained", "party"),
    (0x5B19A4, 0x5B19B8, "obtained", "party"),
    (0x5B1A98, 0x5B1A9C, "obtained", "party"),
    (0x5B1C08, 0x5B1C0C, "obtained", "party"),
    (0x5B1C90, 0x5B1C94, "obtained", "party"),
    (0x5B1D28, 0x5B1D2C, "obtained", "party"),
    (0x612AB8, 0x612AC0, "obtained", "party"),
    (0x629E5C, 0x629E64, "obtained", "party"),
    (0x63BFC8, 0x63BFCC, "obtained", "party"),
    (0x63C07C, 0x63C084, "obtained", "party"),
    (0x64CA70, 0x64CA80, "obtained", "party"),
    (0x31400C, 0x314010, "forged", "party"),
    (0x387D1C, 0x387D20, "forged", "party"),
    (0x4F250C, 0x4F2510, "forged", "obj"),
    (0x644238, 0x64423C, "forged", "obj"),
    (0x6125FC, 0x612604, "treasure", "party"),
    (0x66B3C0, 0x66B3C8, "treasure", "party"),
];

/// Every instruction that the save extension changes.
pub(crate) fn places() -> Vec<u32> {
    SITES.iter().flat_map(|s| [s.0, s.1]).chain(RESET_SITES.iter().map(|s| s.0)).chain([COPY_EPILOGUE]).collect()
}

const COPY_EPILOGUE: u32 = 0x614910;
const COPY_EPILOGUE_WORD: u32 = 0xE8BD87F0;
const RESET_SITES: &[(u32, u32, &str)] =
    &[(0x109A60, 0x116AE0, "obtained"), (0x109AD0, 0x116AE0, "forged"), (0x1159DC, 0x116C10, "forged"), (0x10F580, 0x116C10, "obtained")];
const CAVE: u32 = 0x7242D8;
const CAVE_END: u32 = 0x724360;
const MEMCLR: u32 = 0x116AE0;
const CAVE_B: u32 = 0x724374;
const CAVE_C: u32 = 0x724F28;
const CAVE_C_END: u32 = 0x724F98;
const MEMCPY: u32 = 0x116C10;
/// What the World Tree patch leaves free behind the bytes Luma3DS overwrites: 128 bytes, and 48 at the end
/// (the last 20 of them for `table_extend`'s kill guard).
const TIGHT: u32 = 0x724240;
const TIGHT_END: u32 = 0x7242C0;
const TIGHT_B: u32 = 0x724FD0;
pub const TIGHT_GUARD: u32 = 0x724FE8;

fn rot(v: u32, r: u32) -> u32 {
    v.rotate_left(2 * r)
}
fn imm_ok(v: u32) -> bool {
    (0..16).any(|r| rot(v, r) < 256)
}
fn enc_imm(v: u32) -> Result<u32, String> {
    (0..16).find(|&r| rot(v, r) < 256).map(|r| (r << 8) | rot(v, r)).ok_or_else(|| format!("{v:#x} is not an ARM immediate"))
}
fn dec_imm(w: u32) -> u32 {
    let (r, imm) = ((w >> 8) & 0xF, w & 0xFF);
    imm.rotate_right(2 * r)
}

/// hi + lo == value, both ARM immediates; prefers the hi of the original code.
fn split(value: u32, hi_hint: u32) -> Result<(u32, u32), String> {
    let mut cands = vec![hi_hint];
    cands.extend((4..20).step_by(2).map(|s| value & !((1u32 << s) - 1)));
    for hi in cands {
        if hi <= value && imm_ok(hi) && imm_ok(value - hi) {
            return Ok((hi, value - hi));
        }
    }
    let mut hi = value & !0xFF;
    while hi > 0 {
        if imm_ok(hi) && imm_ok(value - hi) {
            return Ok((hi, value - hi));
        }
        hi -= 0x100;
    }
    Err(format!("cannot split {value:#x}"))
}

fn word(code: &[u8], a: u32) -> u32 {
    let o = (a - BASE) as usize;
    u32::from_le_bytes(code[o..o + 4].try_into().unwrap())
}
fn put(code: &mut [u8], a: u32, w: u32) {
    let o = (a - BASE) as usize;
    code[o..o + 4].copy_from_slice(&w.to_le_bytes());
}
fn is_add_imm(w: u32) -> bool {
    w & 0x0FE0_0000 == 0x0280_0000
}
fn branch(at: u32, target: u32, link: bool, cond: u32) -> u32 {
    (cond << 28) | ((if link { 0xB } else { 0xA }) << 24) | ((target.wrapping_sub(at + 8) >> 2) & 0xFF_FFFF)
}

/// Register numbers the ARM instruction at `a` reads (capstone, like `_reads`).
fn reads(cs: &capstone::Capstone, code: &[u8], a: u32) -> Result<Vec<i32>, String> {
    let o = (a - BASE) as usize;
    let insns = cs.disasm_count(&code[o..o + 4], a as u64, 1).map_err(|e| e.to_string())?;
    let ins = insns.iter().next().ok_or_else(|| format!("{a:#x}: no instruction"))?;
    // what capstone's cs_regs_access reports for ARM: implicit reads, register operands read by the
    // instruction, memory base and index registers
    use capstone::arch::arm::ArmOperandType;
    use capstone::arch::ArchOperand;
    let detail = cs.insn_detail(ins).map_err(|e| e.to_string())?;
    let mut read: Vec<capstone::RegId> = detail.regs_read().to_vec();
    for op in detail.arch_detail().operands() {
        if let ArchOperand::ArmOperand(op) = op {
            match op.op_type {
                ArmOperandType::Reg(r) => {
                    if op.access.is_some_and(|a| a.is_readable()) {
                        read.push(r);
                    }
                }
                ArmOperandType::Mem(m) => {
                    for r in [m.base(), m.index()] {
                        if r.0 != 0 {
                            read.push(r);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(read
        .iter()
        .map(|r| {
            let n = cs.reg_name(*r).unwrap_or_default();
            match n.as_str() {
                "sb" => 9,
                "sl" => 10,
                "fp" => 11,
                "ip" => 12,
                "sp" => 13,
                "lr" => 14,
                "pc" => 15,
                _ => n.strip_prefix('r').and_then(|d| d.parse().ok()).unwrap_or(-1),
            }
        })
        .collect())
}

// ------------------------------------------------------------------------------ tiny ARM encoder

enum Target {
    Abs(u32),
    Label(&'static str),
}

enum Ins {
    W(u32),
    B { cond: u32, link: bool, to: Target },
}

/// One code piece: words at consecutive addresses, branches resolved against labels of all pieces.
struct Piece {
    at: u32,
    ins: Vec<Ins>,
    labels: Vec<(&'static str, u32)>,
}

impl Piece {
    fn new(at: u32) -> Piece {
        Piece { at, ins: vec![], labels: vec![] }
    }
    fn here(&self) -> u32 {
        self.at + 4 * self.ins.len() as u32
    }
    fn label(&mut self, l: &'static str) {
        let h = self.here();
        self.labels.push((l, h));
    }
    fn dp_imm(&mut self, op: u32, rd: u32, rn: u32, imm: u32) -> Result<(), String> {
        self.ins.push(Ins::W(0xE000_0000 | op | (rn << 16) | (rd << 12) | enc_imm(imm)?));
        Ok(())
    }
    fn add(&mut self, rd: u32, rn: u32, imm: u32) -> Result<(), String> {
        self.dp_imm(0x0280_0000, rd, rn, imm)
    }
    fn sub(&mut self, rd: u32, rn: u32, imm: u32) -> Result<(), String> {
        self.dp_imm(0x0240_0000, rd, rn, imm)
    }
    fn subs(&mut self, rd: u32, rn: u32, imm: u32) -> Result<(), String> {
        self.dp_imm(0x0250_0000, rd, rn, imm)
    }
    fn mov(&mut self, rd: u32, imm: u32) -> Result<(), String> {
        self.dp_imm(0x03A0_0000, rd, 0, imm)
    }
    fn w(&mut self, w: u32) {
        self.ins.push(Ins::W(w));
    }
    fn b(&mut self, to: Target, link: bool, cond: u32) {
        self.ins.push(Ins::B { cond, link, to });
    }
    fn bytes(&self, labels: &HashMap<&'static str, u32>) -> Result<Vec<u8>, String> {
        let mut out = vec![];
        for (i, ins) in self.ins.iter().enumerate() {
            let at = self.at + 4 * i as u32;
            let w = match ins {
                Ins::W(w) => *w,
                Ins::B { cond, link, to } => {
                    let t = match to {
                        Target::Abs(a) => *a,
                        Target::Label(l) => *labels.get(l).ok_or_else(|| format!("no label {l}"))?,
                    };
                    branch(at, t, *link, *cond)
                }
            };
            out.extend_from_slice(&w.to_le_bytes());
        }
        Ok(out)
    }
}

const R0: u32 = 0;
const R1: u32 = 1;
const R2: u32 = 2;
const R3: u32 = 3;
const R5: u32 = 5;
const IP: u32 = 12;
const PUSH_R0_LR: u32 = 0xE92D_4001;
const POP_R0_LR: u32 = 0xE8BD_4001;
const POP_EPILOGUE: u32 = 0xE8BD_87F0; // pop {r4, r5, r6, r7, r8, sb, sl, pc}
const BX_LR: u32 = 0xE12F_FF1E;
const AL: u32 = 0xE;
const NE: u32 = 0x1;

/// `_stub`: the three code pieces and their entry points.
fn stub() -> Result<(Vec<(u32, Vec<u8>)>, HashMap<&'static str, u32>), String> {
    let d_obt = new("obtained") - old("obtained");
    let d_frg = old("forged") - new("forged");
    let e_obt = EXT_START - old("obtained");
    let e_frg = old("forged") - EXT_START;
    let (hi_o, lo_o) = split(old("obtained"), 0x4000)?;
    let (hi_f, lo_f) = split(old("forged"), 0x5800)?;
    let _ = (hi_f, lo_f); // computed by the Python stub as well, unused there too
    let (e1, e2) = split(e_frg, 0x900)?;

    let mut a = Piece::new(CAVE);
    a.label("hook_copy");
    a.add(R0, R5, hi_o)?;
    a.add(R0, R0, lo_o)?;
    a.add(R1, R0, d_obt)?;
    a.b(Target::Label("move90"), true, AL);
    a.add(R1, R1, new("forged") - new("obtained") - OLD_BITS / 8)?;
    a.add(R0, R1, d_frg)?;
    a.b(Target::Label("move90"), true, AL);
    a.b(Target::Abs(CAVE_C), false, AL);
    a.w(POP_EPILOGUE);
    a.label("move90");
    a.mov(R2, OLD_BITS / 32)?;
    a.label("move_loop");
    a.w(0xE590_0000 | (R0 << 16) | (R3 << 12)); // ldr r3, [r0]
    a.w(0xE590_0000 | (R1 << 16) | (IP << 12)); // ldr ip, [r1]
    a.w(0xE180_0000 | (IP << 16) | (IP << 12) | R3); // orr ip, ip, r3
    a.w(0xE480_0004 | (R1 << 16) | (IP << 12)); // str ip, [r1], #4
    a.mov(R3, 0)?;
    a.w(0xE480_0004 | (R0 << 16) | (R3 << 12)); // str r3, [r0], #4
    a.subs(R2, R2, 1)?;
    a.b(Target::Label("move_loop"), false, NE);
    a.w(BX_LR);
    a.label("clr_obtained_memclr");
    a.w(PUSH_R0_LR);
    a.b(Target::Abs(MEMCLR), true, AL);
    a.label("clr_obtained_after");
    a.w(POP_R0_LR);
    a.add(R0, R0, e_obt)?;
    a.b(Target::Label("clr_tail"), false, AL);
    a.label("clr_forged_memclr");
    a.w(PUSH_R0_LR);
    a.b(Target::Abs(MEMCLR), true, AL);
    a.b(Target::Label("clr_forged_after"), false, AL);
    a.label("clr_forged_memcpy");
    a.w(PUSH_R0_LR);
    a.b(Target::Abs(MEMCPY), true, AL);
    a.label("clr_forged_after");
    a.w(POP_R0_LR);
    a.sub(R0, R0, e1)?;
    a.sub(R0, R0, e2)?;
    a.label("clr_tail");
    a.mov(R1, EXT_SIZE)?;
    a.b(Target::Abs(MEMCLR), false, AL);

    let mut b = Piece::new(CAVE_B);
    b.label("clr_obtained_memcpy");
    b.w(PUSH_R0_LR);
    b.b(Target::Abs(MEMCPY), true, AL);
    b.b(Target::Label("clr_obtained_after"), false, AL);

    let (ht, lt) = split(old("treasure"), 0x5400)?;
    let (hn, ln) = split(new("treasure"), 0x5300)?;
    let mut c = Piece::new(CAVE_C);
    c.label("move_treasure");
    c.add(R0, R5, ht)?;
    c.add(R0, R0, lt)?;
    c.add(R1, R5, hn)?;
    c.add(R1, R1, ln)?;
    c.mov(R2, TREASURE_OLD_BITS / 32)?;
    c.b(Target::Label("move_loop"), true, AL);
    c.w(0xE1A0_0005); // mov r0, r5
    c.w(POP_EPILOGUE);

    let mut labels = HashMap::new();
    for p in [&a, &b, &c] {
        labels.extend(p.labels.iter().copied());
    }
    let pieces = [&a, &b, &c].iter().map(|p| Ok((p.at, p.bytes(&labels)?))).collect::<Result<Vec<_>, String>>()?;
    Ok((pieces, labels))
}

/// The same stub in 152 instead of 180 bytes, for code with little room. The arrays lie so that each move ends a
/// fixed step before the next one, and the two memclr hooks sit in one straight run of code (0x109A60, 0x109AD0),
/// so the first clears the whole extension for both.
fn stub_tight() -> Result<(Vec<(u32, Vec<u8>)>, HashMap<&'static str, u32>), String> {
    let step = new("forged") - new("obtained") - OLD_BITS / 8;
    let (hi_o, lo_o) = split(old("obtained"), 0x4000)?;
    let (e1, e2) = split(old("forged") - EXT_START, 0x900)?;
    if new("treasure") - new("forged") - OLD_BITS / 8 != step {
        return Err("the save extension's arrays moved".into());
    }

    let mut a = Piece::new(TIGHT);
    a.label("hook_copy");
    a.add(R0, R5, hi_o)?;
    a.add(R0, R0, lo_o)?;
    a.add(R1, R0, new("obtained") - old("obtained"))?;
    a.b(Target::Label("move90"), true, AL);
    a.add(R1, R1, step)?;
    a.add(R0, R1, old("forged") - new("forged"))?;
    a.b(Target::Label("move90"), true, AL);
    a.add(R1, R1, step)?;
    a.add(R0, R1, old("treasure") - new("treasure"))?;
    a.mov(R2, TREASURE_OLD_BITS / 32)?;
    a.b(Target::Label("move_loop"), true, AL);
    a.w(0xE1A0_0005); // mov r0, r5
    a.w(POP_EPILOGUE);
    a.label("move90");
    a.mov(R2, OLD_BITS / 32)?;
    a.label("move_loop");
    a.w(0xE590_0000 | (R0 << 16) | (R3 << 12)); // ldr r3, [r0]
    a.w(0xE590_0000 | (R1 << 16) | (IP << 12)); // ldr ip, [r1]
    a.w(0xE180_0000 | (IP << 16) | (IP << 12) | R3); // orr ip, ip, r3
    a.w(0xE480_0004 | (R1 << 16) | (IP << 12)); // str ip, [r1], #4
    a.mov(R3, 0)?;
    a.w(0xE480_0004 | (R0 << 16) | (R3 << 12)); // str r3, [r0], #4
    a.subs(R2, R2, 1)?;
    a.b(Target::Label("move_loop"), false, NE);
    a.w(BX_LR);
    a.label("clr_obtained_memclr");
    a.w(PUSH_R0_LR);
    a.b(Target::Abs(MEMCLR), true, AL);
    a.b(Target::Label("clr_obtained_after"), false, AL);
    a.label("clr_obtained_memcpy");
    a.w(PUSH_R0_LR);
    a.b(Target::Abs(MEMCPY), true, AL);
    a.label("clr_obtained_after");
    a.w(POP_R0_LR);
    a.add(R0, R0, EXT_START - old("obtained"))?;
    a.label("clr_tail");
    a.mov(R1, EXT_SIZE)?;
    a.b(Target::Abs(MEMCLR), false, AL);

    let mut b = Piece::new(TIGHT_B);
    b.label("clr_forged_memcpy");
    b.w(PUSH_R0_LR);
    b.b(Target::Abs(MEMCPY), true, AL);
    b.w(POP_R0_LR);
    b.sub(R0, R0, e1)?;
    b.sub(R0, R0, e2)?;
    b.b(Target::Label("clr_tail"), false, AL);

    let mut labels = HashMap::new();
    for p in [&a, &b] {
        labels.extend(p.labels.iter().copied());
    }
    let pieces = [&a, &b].iter().map(|p| Ok((p.at, p.bytes(&labels)?))).collect::<Result<Vec<_>, String>>()?;
    Ok((pieces, labels))
}

/// `installed`.
pub fn installed(code: &[u8]) -> Result<bool, String> {
    if word(code, COPY_EPILOGUE) == COPY_EPILOGUE_WORD {
        return Ok(false);
    }
    if word(code, 0x6125FC) == 0xE280_0B15 {
        return Err("code.bin has an older save extension without chests; rebuild it from the version's code".into());
    }
    Ok(true)
}

/// `install`: `code` with the save extension; refuses if any site is not the expected instruction.
pub fn install(code: &[u8]) -> Result<(Vec<u8>, Vec<String>), String> {
    if installed(code)? {
        return Ok((code.to_vec(), vec!["save extension already installed".into()]));
    }
    use capstone::prelude::*;
    let cs = capstone::Capstone::new().arm().mode(capstone::arch::arm::ArchMode::Arm).detail(true).build().map_err(|e| e.to_string())?;
    let mut out = code.to_vec();
    let mut log = vec![];
    for &(hi_a, lo_a, arr, base) in SITES {
        let (hw, lw) = (word(code, hi_a), word(code, lo_a));
        if !(is_add_imm(hw) && is_add_imm(lw)) {
            return Err(format!("{hi_a:#x}/{lo_a:#x}: not an add-immediate pair"));
        }
        let (rd_hi, rd_lo, rn_lo) = ((hw >> 12) & 0xF, (lw >> 12) & 0xF, (lw >> 16) & 0xF);
        if rd_hi != rd_lo || rn_lo != rd_lo {
            return Err(format!("{hi_a:#x}/{lo_a:#x}: registers do not chain"));
        }
        let (hi, lo) = (dec_imm(hw & 0xFFF), dec_imm(lw & 0xFFF));
        let extra = if base == "obj" { PARTY_IN_OBJ } else { 0 };
        let off = old(arr) + extra;
        if hi.wrapping_add(lo) != off {
            return Err(format!("{hi_a:#x}/{lo_a:#x}: forms {:#x}, expected {off:#x}", hi.wrapping_add(lo)));
        }
        let mut a = hi_a + 4;
        while a < lo_a {
            if reads(&cs, code, a)?.contains(&(rd_lo as i32)) {
                return Err(format!("{a:#x} reads r{rd_lo} between {hi_a:#x} and {lo_a:#x}"));
            }
            a += 4;
        }
        let new_off = new(arr) + extra;
        let (nhi, nlo) = split(new_off, hi)?;
        put(&mut out, hi_a, (hw & !0xFFF) | enc_imm(nhi)?);
        put(&mut out, lo_a, (lw & !0xFFF) | enc_imm(nlo)?);
        log.push(format!("{hi_a:#x} {arr} {base}+{off:#x} -> +{new_off:#x}"));
    }
    let limits: HashMap<u32, u32> =
        [(CAVE, CAVE_END), (CAVE_B, CAVE_B + 12), (CAVE_C, CAVE_C_END), (TIGHT, TIGHT_END), (TIGHT_B, TIGHT_GUARD)].into();
    let free = |pieces: &[(u32, Vec<u8>)]| {
        pieces.iter().all(|(at, data)| code[(at - BASE) as usize..][..data.len()].iter().all(|&b| b == 0))
    };
    let (mut pieces, mut lab) = stub()?;
    if !free(&pieces) {
        (pieces, lab) = stub_tight()?;
        if !free(&pieces) {
            return Err("this game version's patch leaves no room in the game code for the bigger save data that new items and chests need".into());
        }
    }
    for (at, data) in &pieces {
        if at + data.len() as u32 > limits[at] {
            return Err(format!("stub at {at:#x} is {} bytes, room {}", data.len(), limits[at] - at));
        }
        let o = (at - BASE) as usize;
        out[o..o + data.len()].copy_from_slice(data);
    }
    put(&mut out, COPY_EPILOGUE, branch(COPY_EPILOGUE, lab["hook_copy"], false, AL));
    for &(at, target, arr) in RESET_SITES {
        if word(code, at) != branch(at, target, true, AL) {
            return Err(format!("{at:#x}: not bl {target:#x}"));
        }
        let name = match (arr, target) {
            ("obtained", MEMCLR) => "clr_obtained_memclr",
            ("forged", MEMCLR) => "clr_forged_memclr",
            ("obtained", _) => "clr_obtained_memcpy",
            _ => "clr_forged_memcpy",
        };
        // the tight stub has no hook of its own for the second memclr of the same function
        if let Some(&to) = lab.get(name) {
            put(&mut out, at, branch(at, to, true, AL));
        }
    }
    let stubs: Vec<String> = pieces.iter().map(|(a, d)| format!("{a:#x}+{}", d.len())).collect();
    log.push(format!("{} sites moved; stubs at {}; copy hook, {} reset hooks", SITES.len(), stubs.join(", "), RESET_SITES.iter().filter(|s| word(&out, s.0) != word(code, s.0)).count()));
    Ok((out, log))
}

#[cfg(test)]
mod tests {
    //! Rust twin of tests/test_save_ext.py (skipped without the extracted game). The Python test's
    //! `S.check` also runs the ARMv6K check (tools/check_armv6k.py, ported with RP3h); here: Luma only.
    use super::*;
    use std::path::{Path, PathBuf};

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
    }
    fn bases() -> Vec<(&'static str, Vec<u8>)> {
        let r = root();
        let mut out = vec![];
        if let Ok(c) = std::fs::read(r.join("original/exefs/code.decompressed.bin")) {
            out.push(("retail", c));
        }
        if let Ok(c) = std::fs::read(r.join("versions/en/code/code.decompressed.bin")) {
            out.push(("en", c));
        }
        if let Ok(c) = std::fs::read(std::env::var("DQXI_WTT_CODE").map(PathBuf::from).unwrap_or(r.join("versions/wtt/code/code.decompressed.bin"))) {
            out.push(("wtt", c));
        }
        out
    }
    fn site_sum(code: &[u8], a: u32) -> u32 {
        dec_imm(word(code, a) & 0xFFF)
    }

    #[test]
    fn installs_and_passes_real_3ds_checks() {
        for (name, code) in bases() {
            let code = crate::table_extend::install_kill_guard(&code).unwrap().0;
            let (out, _) = install(&code).unwrap();
            assert!(installed(&out).unwrap(), "{name}");
            assert_eq!(crate::codebin::luma_check(&root(), &out).unwrap(), Vec::<String>::new(), "{name}");
            assert_eq!(install(&out).unwrap().0, out, "{name}: idempotent");
        }
    }

    #[test]
    fn every_site_forms_the_new_offset_and_nothing_else_changes() {
        let Some((_, retail)) = bases().into_iter().next() else { return };
        let out = install(&retail).unwrap().0;
        for &(hi_a, lo_a, arr, base) in SITES {
            let want = new(arr) + if base == "obj" { PARTY_IN_OBJ } else { 0 };
            assert_eq!(site_sum(&out, hi_a) + site_sum(&out, lo_a), want, "{hi_a:#x}");
        }
        let mut allowed: Vec<u32> = SITES.iter().flat_map(|s| [s.0, s.1]).collect();
        allowed.push(COPY_EPILOGUE);
        allowed.extend(RESET_SITES.iter().map(|s| s.0));
        let stubs = [(CAVE, CAVE_END), (CAVE_B, CAVE_B + 12), (CAVE_C, CAVE_C_END)];
        for o in (0..out.len()).step_by(4) {
            if out[o..o + 4] != retail[o..o + 4] {
                let a = BASE + o as u32;
                assert!(allowed.contains(&a) || stubs.iter().any(|(x, y)| *x <= a && a < *y), "unexpected change at {a:#x}");
            }
        }
        assert_eq!(SITES.iter().filter(|s| s.2 == "treasure").count(), 2);
    }

    /// Runs the few instruction forms the stubs use, from `pc` until it returns to 0; memory is one object at 0.
    fn run(pieces: &[(u32, Vec<u8>)], mut pc: u32, regs: [u32; 16], mem: &mut [u8]) {
        let mut r = regs;
        let (mut z, mut stack) = (false, vec![0xAAu32; 8]); // what the epilogue pops: r4-r10, then pc
        stack[0] = 0;
        r[14] = 0;
        let ld = |m: &[u8], a: u32| u32::from_le_bytes(m[a as usize..][..4].try_into().unwrap());
        for _ in 0..10_000 {
            if pc == 0 {
                return;
            }
            if pc == MEMCLR || pc == MEMCPY {
                let (d, n) = (r[0] as usize, if pc == MEMCLR { r[1] } else { r[2] } as usize);
                if pc == MEMCLR { mem[d..d + n].fill(0) } else { mem.copy_within(r[1] as usize..r[1] as usize + n, d) }
                (r[0], r[1], r[2], r[3], r[12]) = (0xBAD, 0xBAD, 0xBAD, 0xBAD, 0xBAD); // callee may change these
                pc = r[14];
                continue;
            }
            let (at, d) = pieces.iter().find(|(at, d)| *at <= pc && pc < at + d.len() as u32).unwrap_or_else(|| panic!("ran to {pc:#x}"));
            let w = ld(d, pc - at);
            let (rn, rd) = ((w >> 16 & 15) as usize, (w >> 12 & 15) as usize);
            let next = pc + 4;
            match w {
                POP_EPILOGUE => {
                    pc = stack[0];
                    continue;
                }
                PUSH_R0_LR => stack.extend([r[14], r[0]]),
                POP_R0_LR => (r[0], r[14]) = (stack.pop().unwrap(), stack.pop().unwrap()),
                BX_LR => {
                    pc = r[14];
                    continue;
                }
                0xE1A0_0005 => r[0] = r[5],
                _ if w >> 25 & 7 == 5 => {
                    if w >> 28 == AL || !z {
                        if w >> 24 & 1 == 1 {
                            r[14] = next;
                        }
                        pc = pc.wrapping_add(8).wrapping_add(((w << 8) as i32 >> 6) as u32);
                        continue;
                    }
                }
                _ => match w & 0xFFF0_0000 {
                    0xE280_0000 => r[rd] = r[rn].wrapping_add(dec_imm(w & 0xFFF)),
                    0xE240_0000 => r[rd] = r[rn].wrapping_sub(dec_imm(w & 0xFFF)),
                    0xE250_0000 => {
                        r[rd] = r[rn].wrapping_sub(dec_imm(w & 0xFFF));
                        z = r[rd] == 0;
                    }
                    0xE3A0_0000 => r[rd] = dec_imm(w & 0xFFF),
                    0xE180_0000 => r[rd] = r[rn] | r[(w & 15) as usize],
                    0xE590_0000 => r[rd] = ld(mem, r[rn] + (w & 0xFFF)),
                    0xE480_0000 => {
                        mem[r[rn] as usize..][..4].copy_from_slice(&r[rd].to_le_bytes());
                        r[rn] += w & 0xFFF;
                    }
                    _ => panic!("{pc:#x}: {w:#010x}"),
                },
            }
            pc = next;
        }
        panic!("no end");
    }

    #[test]
    fn the_tight_stub_does_the_same() {
        let (full, fl) = stub().unwrap();
        let (tight, tl) = stub_tight().unwrap();
        assert!(tight.iter().map(|p| p.1.len()).sum::<usize>() + 20 <= 128 + 48);
        let mut seed = 7u32;
        let start: Vec<u8> = (0..0x9000).map(|_| { seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345); (seed >> 16) as u8 }).collect();
        let base = 0x100; // the save object
        // (hook, r0, r1, r2): what the game passes at each site
        let copy = [("hook_copy", 0, 0, 0)];
        let reset = [("clr_obtained_memclr", base + old("obtained"), 0x168, 0), ("clr_forged_memclr", base + old("forged"), 0x168, 0)];
        let load_o = [("clr_obtained_memcpy", base + old("obtained"), 0x8000, 0x168)];
        let load_f = [("clr_forged_memcpy", base + old("forged"), 0x8000, 0x168)];
        for calls in [&copy[..], &reset[..], &load_o[..], &load_f[..]] {
            let after = |pieces: &[(u32, Vec<u8>)], lab: &HashMap<&'static str, u32>| {
                let mut m = start.clone();
                for &(hook, r0, r1, r2) in calls {
                    let mut r = [0x5555u32; 16];
                    (r[0], r[1], r[2], r[5]) = (r0, r1, r2, base);
                    // no hook: the game's own memclr runs
                    match lab.get(hook) {
                        Some(&pc) => run(pieces, pc, r, &mut m),
                        None => m[r0 as usize..(r0 + r1) as usize].fill(0),
                    }
                }
                m
            };
            let (a, b) = (after(&full, &fl), after(&tight, &tl));
            assert!(a == b && a != start, "{}", calls[0].0);
        }
    }

    #[test]
    fn layout_fits_the_free_save_area() {
        assert!(EXT_START <= new("obtained"));
        assert!(new("obtained") + CAPACITY / 8 <= new("forged"));
        assert!(new("forged") + CAPACITY / 8 <= new("treasure"));
        assert!(new("treasure") + TREASURE_CAPACITY / 8 <= EXT_START + EXT_SIZE);
    }
}
