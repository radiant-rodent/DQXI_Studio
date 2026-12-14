//! Built-in documentation shown when hovering instructions and language words:
//! Squirrel 2.2 bytecode opcodes, common ARM/VFP mnemonics and Squirrel keywords.
//! Operands in the Squirrel listing are `OP arg0 arg1 arg2 arg3`.

/// Squirrel 2.2 opcode -> (operands, description).
pub fn squirrel_opcode(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "LINE" => ("line", "Debug line marker; no effect on execution."),
        "LOAD" => ("dst lit", "dst = literal[lit] (string or other constant from the literal table)."),
        "LOADINT" => ("dst value", "dst = integer value encoded in arg1."),
        "LOADFLOAT" => ("dst bits", "dst = float whose IEEE bits are arg1."),
        "DLOAD" => ("dst1 lit1 dst2 lit2", "Two LOADs in one: dst1 = literal[lit1]; dst2 = literal[lit2]."),
        "TAILCALL" => ("dst closure args n", "Call that reuses the current frame (return f(...))."),
        "CALL" => ("dst closure base nargs", "dst = closure(stack[base..base+nargs]); stack[base] is `this`."),
        "PREPCALL" => ("closure key obj this", "closure = obj[key]; this = obj. Prepares a method call with a key in a register."),
        "PREPCALLK" => ("closure lit obj this", "closure = obj[literal[lit]]; this = obj. Prepares `obj.Name(...)`; obj 0 is the environment (`this`), so it is also how plain calls like Foo() look up Foo."),
        "GETK" => ("dst lit obj", "dst = obj[literal[lit]] (field or global read by constant name)."),
        "MOVE" => ("dst src", "dst = src."),
        "DMOVE" => ("dst1 src1 dst2 src2", "Two MOVEs in one."),
        "NEWSLOT" => ("dst table key value", "table[key] <- value (create the slot). dst 0xFF discards the result."),
        "NEWSLOTA" => ("flags table key value", "table[key] <- value with attributes (class members, `static`)."),
        "DELETE" => ("dst table key", "dst = delete table[key]."),
        "SET" => ("dst obj key value", "obj[key] = value (slot must exist)."),
        "GET" => ("dst obj key", "dst = obj[key]."),
        "EQ" => ("dst a b", "dst = (a == b); arg3 = 1 means b is a literal index."),
        "NE" => ("dst a b", "dst = (a != b); arg3 = 1 means b is a literal index."),
        "ARITH" => ("dst a b op", "dst = a <op> b; op is the operator character (+ - * / %)."),
        "BITW" => ("dst a b op", "Bitwise dst = a <op> b (& | ^ << >> >>>)."),
        "RETURN" => ("mode value", "Return from the function; mode 0xFF returns null, otherwise stack[value]."),
        "LOADNULLS" => ("first count", "Set count registers starting at first to null."),
        "LOADROOTTABLE" => ("dst", "dst = the root table (globals)."),
        "LOADBOOL" => ("dst value", "dst = (value != 0)."),
        "JMP" => ("- offset", "Unconditional jump by offset instructions (relative to the next one)."),
        "JNZ" => ("cond offset", "Jump by offset if cond is true."),
        "JZ" => ("cond offset", "Jump by offset if cond is false/null/0."),
        "LOADFREEVAR" => ("dst index", "dst = outer (free) variable index of the closure."),
        "VARGC" => ("dst", "dst = number of extra arguments (vargc) of a `...` function."),
        "GETVARGV" => ("dst index", "dst = vargv[index]."),
        "NEWTABLE" => ("dst size", "dst = {} with room for size slots."),
        "NEWARRAY" => ("dst size", "dst = [] with room for size items."),
        "APPENDARRAY" => ("array value isLit", "array.append(value)."),
        "GETPARENT" => ("dst obj", "dst = obj's parent/delegate."),
        "COMPARITH" => ("dst obj key op", "obj[key] <op>= value (compound assignment)."),
        "COMPARITHL" => ("dst local value op", "local <op>= value."),
        "INC" => ("dst obj key step", "++/-- on obj[key], result is the new value."),
        "INCL" => ("dst local step", "++/-- on a local, result is the new value."),
        "PINC" => ("dst obj key step", "Postfix ++/-- on obj[key], result is the old value."),
        "PINCL" => ("dst local step", "Postfix ++/-- on a local, result is the old value."),
        "CMP" => ("dst a b op", "dst = a <op> b with op one of > >= < <= (encoded in arg3)."),
        "EXISTS" => ("dst obj key", "dst = key in obj."),
        "INSTANCEOF" => ("dst a b", "dst = a instanceof b."),
        "AND" => ("dst a offset", "Short-circuit &&: if a is false, dst = a and skip offset instructions."),
        "OR" => ("dst a offset", "Short-circuit ||: if a is true, dst = a and skip offset instructions."),
        "NEG" => ("dst a", "dst = -a."),
        "NOT" => ("dst a", "dst = !a."),
        "BWNOT" => ("dst a", "dst = ~a."),
        "CLOSURE" => ("dst func", "dst = new closure of the nested function prototype func."),
        "YIELD" => ("dst value", "Suspend the generator, yielding value."),
        "RESUME" => ("dst gen", "dst = resume gen."),
        "FOREACH" => ("container key value jump", "One step of a foreach loop; jumps out when done."),
        "POSTFOREACH" => ("container - - jump", "Loop back for foreach over generators."),
        "DELEGATE" => ("dst obj delegate", "dst = obj with its delegate set (`delegate d : obj`)."),
        "CLONE" => ("dst obj", "dst = clone obj."),
        "TYPEOF" => ("dst obj", "dst = typeof obj."),
        "PUSHTRAP" => ("- offset", "Begin try block; catch handler is at offset."),
        "POPTRAP" => ("count", "Leave count try blocks."),
        "THROW" => ("value", "throw value."),
        "CLASS" => ("dst base attrs", "dst = new class (extends base)."),
        _ => return None,
    })
}

/// ARM / Thumb / VFP mnemonic -> description. Condition and flag suffixes are stripped.
pub fn arm_mnemonic(word: &str) -> Option<(String, &'static str)> {
    let w = word.to_ascii_lowercase();
    let w = w.trim_end_matches(".w").trim_end_matches(".n");
    let base = |m: &str| -> Option<&'static str> {
        Some(match m {
            "b" => "Branch to the target address.",
            "bl" => "Branch with link: call the target function (return address in lr).",
            "blx" => "Call and switch between ARM and Thumb state.",
            "bx" => "Branch to a register, switching ARM/Thumb on bit 0 (`bx lr` returns).",
            "cbz" => "Thumb: branch if the register is zero.",
            "cbnz" => "Thumb: branch if the register is not zero.",
            "mov" => "Move a register or immediate into a register.",
            "movw" => "Move a 16-bit immediate into the low half (clears the top half).",
            "movt" => "Move a 16-bit immediate into the top half, keeping the low half.",
            "mvn" => "Move the bitwise NOT of the operand.",
            "add" => "Add.",
            "adc" => "Add with carry.",
            "sub" => "Subtract.",
            "sbc" => "Subtract with carry.",
            "rsb" => "Reverse subtract (operand - register).",
            "mul" => "Multiply (low 32 bits).",
            "mla" => "Multiply-accumulate: rd = rn * rm + ra.",
            "mls" => "Multiply-subtract: rd = ra - rn * rm.",
            "umull" => "Unsigned 32x32 -> 64-bit multiply.",
            "smull" => "Signed 32x32 -> 64-bit multiply.",
            "umlal" => "Unsigned 64-bit multiply-accumulate.",
            "smlal" => "Signed 64-bit multiply-accumulate.",
            "sdiv" | "udiv" => "Integer divide (not on ARMv6K: the game calls a helper instead).",
            "and" => "Bitwise AND.",
            "orr" => "Bitwise OR.",
            "eor" => "Bitwise exclusive OR.",
            "bic" => "Bit clear: rd = rn AND NOT operand.",
            "lsl" => "Logical shift left.",
            "lsr" => "Logical shift right.",
            "asr" => "Arithmetic shift right (keeps the sign).",
            "ror" => "Rotate right.",
            "cmp" => "Compare: set flags for rn - operand.",
            "cmn" => "Compare negative: set flags for rn + operand.",
            "tst" => "Test bits: set flags for rn AND operand.",
            "teq" => "Test equivalence: set flags for rn XOR operand.",
            "ldr" => "Load a 32-bit word from memory (`[pc, #x]` loads a literal-pool constant).",
            "ldrb" => "Load an unsigned byte.",
            "ldrsb" => "Load a signed byte.",
            "ldrh" => "Load an unsigned halfword.",
            "ldrsh" => "Load a signed halfword.",
            "ldrd" => "Load two words into a register pair.",
            "str" => "Store a 32-bit word to memory.",
            "strb" => "Store a byte.",
            "strh" => "Store a halfword.",
            "strd" => "Store a register pair.",
            "ldm" | "ldmia" | "ldmfd" => "Load multiple registers (increment after).",
            "ldmdb" | "ldmea" => "Load multiple registers (decrement before).",
            "stm" | "stmia" | "stmea" => "Store multiple registers (increment after).",
            "stmdb" | "stmfd" => "Store multiple registers (decrement before) - a push.",
            "push" => "Push registers onto the stack (function prologue).",
            "pop" => "Pop registers from the stack; popping pc returns.",
            "nop" => "No operation.",
            "it" | "ite" | "itt" | "itte" | "itee" | "ittt" | "itet" => "Thumb If-Then: the next 1-4 instructions are conditional.",
            "uxtb" => "Zero-extend a byte to 32 bits.",
            "uxth" => "Zero-extend a halfword to 32 bits.",
            "sxtb" => "Sign-extend a byte to 32 bits.",
            "sxth" => "Sign-extend a halfword to 32 bits.",
            "clz" => "Count leading zeros.",
            "rev" => "Reverse byte order.",
            "svc" | "swi" => "Supervisor call into the 3DS kernel.",
            "mrs" => "Read a status register.",
            "msr" => "Write a status register.",
            "adr" => "Address of a pc-relative label.",
            "vldr" => "VFP: load a single/double from memory.",
            "vstr" => "VFP: store a single/double to memory.",
            "vmov" => "VFP: move between VFP and core registers or load an immediate.",
            "vadd" => "VFP: floating-point add.",
            "vsub" => "VFP: floating-point subtract.",
            "vmul" => "VFP: floating-point multiply.",
            "vdiv" => "VFP: floating-point divide.",
            "vmla" => "VFP: multiply-accumulate.",
            "vmls" => "VFP: multiply-subtract.",
            "vneg" => "VFP: negate.",
            "vabs" => "VFP: absolute value.",
            "vsqrt" => "VFP: square root.",
            "vcmp" | "vcmpe" => "VFP: compare (flags go to FPSCR; follow with vmrs).",
            "vmrs" => "VFP: copy FPSCR flags to the core (`vmrs APSR_nzcv, fpscr`).",
            "vcvt" => "VFP: convert between integer and float or float sizes.",
            "vpush" => "VFP: push VFP registers.",
            "vpop" => "VFP: pop VFP registers.",
            "vldmia" | "vldm" => "VFP: load multiple registers.",
            "vstmia" | "vstm" | "vstmdb" => "VFP: store multiple registers.",
            _ => return None,
        })
    };
    if let Some(doc) = base(w) {
        return Some((w.to_string(), doc));
    }
    // strip an `s` (set flags) and/or a condition code suffix: addeq, movsne, bne, ldrbne ...
    const CONDS: [(&str, &str); 15] = [
        ("eq", "if equal (Z)"), ("ne", "if not equal"), ("cs", "if carry set / unsigned >="),
        ("hs", "if unsigned >="), ("cc", "if carry clear / unsigned <"), ("lo", "if unsigned <"),
        ("mi", "if negative"), ("pl", "if positive or zero"), ("hi", "if unsigned >"),
        ("ls", "if unsigned <="), ("ge", "if signed >="), ("lt", "if signed <"),
        ("gt", "if signed >"), ("le", "if signed <="), ("al", "always"),
    ];
    for (cond, _) in CONDS {
        if let Some(stem) = w.strip_suffix(cond) {
            for stem in [stem, stem.strip_suffix('s').unwrap_or(stem)] {
                if let Some(doc) = base(stem) {
                    let when = CONDS.iter().find(|(c, _)| *c == cond).map(|(_, d)| *d).unwrap_or("");
                    return Some((format!("{stem} ({when})"), doc));
                }
            }
        }
    }
    if let Some(stem) = w.strip_suffix('s')
        && let Some(doc) = base(stem) {
            return Some((format!("{stem} (sets flags)"), doc));
        }
    None
}

pub fn arm_register(word: &str) -> Option<&'static str> {
    Some(match word.to_ascii_lowercase().as_str() {
        "r0" => "Argument 1 / return value (caller-saved).",
        "r1" => "Argument 2 (caller-saved).",
        "r2" => "Argument 3 (caller-saved).",
        "r3" => "Argument 4 (caller-saved).",
        "r4" | "r5" | "r6" | "r7" | "r8" | "r10" | "r11" => "Callee-saved register.",
        "r9" | "sb" => "Callee-saved (platform register).",
        "r12" | "ip" => "Intra-procedure scratch register.",
        "r13" | "sp" => "Stack pointer.",
        "r14" | "lr" => "Link register: return address of the current call.",
        "r15" | "pc" => "Program counter (reads as this instruction + 8 in ARM, + 4 in Thumb).",
        "fp" => "Frame pointer (r11).",
        "sl" => "r10.",
        "cpsr" | "apsr" | "apsr_nzcv" => "Status flags (N Z C V) and mode bits.",
        "fpscr" => "VFP status/control register.",
        w if w.starts_with('s') => "VFP single-precision register (float). s0-s1 carry float arguments/results.",
        w if w.starts_with('d') => "VFP double-precision register (pair of s registers); d8-d15 are callee-saved.",
        _ => return None,
    })
}

pub fn squirrel_word(word: &str) -> Option<&'static str> {
    Some(match word {
        "local" => "Declares a local variable.",
        "function" => "Declares a function; inside a table `function Name(...)` adds the slot Name.",
        "foreach" => "foreach (key, value in container) iterates tables, arrays and generators.",
        "delegate" => "`delegate parent : table` makes lookups that miss in table fall back to parent.",
        "vargc" => "Number of extra arguments passed to a function declared with `...`.",
        "vargv" => "Array of the extra arguments of a `...` function (vargv[0] is the first).",
        "this" => "The environment object of the call; for event functions it is the area table.",
        "clone" => "Shallow copy of a table, array or instance.",
        "typeof" => "Type name of a value: \"integer\", \"table\", \"closure\" ...",
        "resume" => "Resumes a generator.",
        "yield" => "Suspends a generator, returning a value to the resumer.",
        "newthread" => "newthread(func) creates a coroutine; the game runs events as threads (see RegistThread).",
        "getroottable" => "Returns the root (global) table.",
        "suspend" => "Suspends the current thread until the engine wakes it up (used for waiting in events).",
        "print" => "Prints to the Squirrel output (unused by the retail game).",
        "call" => "closure.call(this, args...) calls a closure with an explicit environment.",
        "wakeup" => "thread.wakeup(value) resumes a suspended thread.",
        "len" => "Number of items/slots.",
        "tostring" => "String form of the value.",
        "tointeger" => "Integer value.",
        "tofloat" => "Float value.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditional_mnemonics_resolve() {
        assert!(arm_mnemonic("bl").is_some());
        assert_eq!(arm_mnemonic("bne").unwrap().0, "b (if not equal)");
        assert_eq!(arm_mnemonic("addseq").unwrap().0, "add (if equal (Z))");
        assert_eq!(arm_mnemonic("movs").unwrap().0, "mov (sets flags)");
        assert!(arm_mnemonic("ldr.w").is_some());
        assert!(arm_mnemonic("zzz").is_none());
    }

    #[test]
    fn listing_opcodes_have_docs() {
        for op in "LOADINT CALL PREPCALLK MOVE LOAD GETK GETVARGV LOADBOOL JZ EQ JMP RETURN VARGC \
                   NEWSLOTA CLOSURE NEG DMOVE DLOAD SET PREPCALL LOADFLOAT AND NEWTABLE NEWSLOT \
                   DELEGATE CMP OR NOT NE PINCL LOADNULLS ARITH"
            .split_whitespace()
        {
            assert!(squirrel_opcode(op).is_some_and(|(_, d)| !d.is_empty()), "{op}");
        }
    }
}

/// Opcode names accepted by the Squirrel listing assembler (for autocomplete).
pub const SQUIRREL_OPCODES: &[&str] = &[
    "LINE", "LOAD", "LOADINT", "LOADFLOAT", "DLOAD", "TAILCALL", "CALL", "PREPCALL", "PREPCALLK",
    "GETK", "MOVE", "NEWSLOT", "DELETE", "SET", "GET", "EQ", "NE", "ARITH", "BITW", "RETURN",
    "LOADNULLS", "LOADROOTTABLE", "LOADBOOL", "DMOVE", "JMP", "JNZ", "JZ", "LOADFREEVAR", "VARGC",
    "GETVARGV", "NEWTABLE", "NEWARRAY", "APPENDARRAY", "GETPARENT", "COMPARITH", "COMPARITHL",
    "INC", "INCL", "PINC", "PINCL", "CMP", "EXISTS", "INSTANCEOF", "AND", "OR", "NEG", "NOT",
    "BWNOT", "CLOSURE", "YIELD", "RESUME", "FOREACH", "POSTFOREACH", "DELEGATE", "CLONE",
    "TYPEOF", "PUSHTRAP", "POPTRAP", "THROW", "CLASS", "NEWSLOTA",
];
