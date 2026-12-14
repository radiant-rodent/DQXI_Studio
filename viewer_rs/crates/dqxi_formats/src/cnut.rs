//! Compiled Squirrel scripts (`.cnut`, Squirrel 2.2 bytecode). Port of `tools/sqbin.py`:
//! `parse`, `build` (bit-exact rebuild), `disasm` (the annotated listing in `script.nut`) and the text
//! assembler (`assemble_nut` + `pack_asm`, RP3e).

use crate::pyrepr::{float_repr, str_repr};

const HEAD: &[u8; 4] = b"RIQS";
const PART: &[u8; 4] = b"TRAP";
const TAIL: &[u8; 4] = b"LIAT";
pub const OT_NULL: u32 = 0x0100_0001;
pub const OT_INTEGER: u32 = 0x0500_0002;
pub const OT_FLOAT: u32 = 0x0500_0004;
pub const OT_BOOL: u32 = 0x0100_0008;
pub const OT_STRING: u32 = 0x0800_0010;

pub const OPS: [&str; 61] = [
    "LINE", "LOAD", "LOADINT", "LOADFLOAT", "DLOAD", "TAILCALL", "CALL", "PREPCALL", "PREPCALLK", "GETK", "MOVE",
    "NEWSLOT", "DELETE", "SET", "GET", "EQ", "NE", "ARITH", "BITW", "RETURN", "LOADNULLS", "LOADROOTTABLE", "LOADBOOL",
    "DMOVE", "JMP", "JNZ", "JZ", "LOADFREEVAR", "VARGC", "GETVARGV", "NEWTABLE", "NEWARRAY", "APPENDARRAY", "GETPARENT",
    "COMPARITH", "COMPARITHL", "INC", "INCL", "PINC", "PINCL", "CMP", "EXISTS", "INSTANCEOF", "AND", "OR", "NEG", "NOT",
    "BWNOT", "CLOSURE", "YIELD", "RESUME", "FOREACH", "POSTFOREACH", "DELEGATE", "CLONE", "TYPEOF", "PUSHTRAP",
    "POPTRAP", "THROW", "CLASS", "NEWSLOTA",
];

pub fn op(name: &str) -> u8 {
    OPS.iter().position(|o| *o == name).unwrap() as u8
}

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Null,
    Int(i32),
    /// the f32 widened to f64, as Python holds it
    Float(f64),
    /// raw u32 (Python keeps the integer; rebuilt as 1 when non-zero)
    Bool(u32),
    Str(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Obj {
    pub ty: u32,
    pub val: Val,
}

impl Obj {
    /// `repr(value)` (Python's `{o.value!r}`); `None` for null.
    pub fn value_repr(&self) -> String {
        match &self.val {
            Val::Null => "None".into(),
            Val::Int(i) => i.to_string(),
            Val::Float(f) => float_repr(*f),
            Val::Bool(b) => b.to_string(),
            Val::Str(s) => str_repr(s),
        }
    }
    /// `str(value)` (`{o.value}`).
    pub fn value_str(&self) -> String {
        match &self.val {
            Val::Null => "None".into(),
            Val::Str(s) => s.clone(),
            _ => self.value_repr(),
        }
    }
    /// `repr(Obj)`: the value's repr, `null` for a null object.
    pub fn repr(&self) -> String {
        if self.ty == OT_NULL { "null".into() } else { self.value_repr() }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Insn {
    pub op: u8,
    pub arg0: u8,
    pub arg1: i32,
    pub arg2: u8,
    pub arg3: u8,
}

impl Insn {
    pub fn repr(&self) -> String {
        let name = OPS.get(self.op as usize).map(|s| s.to_string()).unwrap_or_else(|| self.op.to_string());
        format!("{name:<10} {:3} {:6} {:3} {:3}", self.arg0, self.arg1, self.arg2, self.arg3)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Func {
    pub sourcename: Obj,
    pub name: Obj,
    pub literals: Vec<Obj>,
    pub parameters: Vec<Obj>,
    pub outervalues: Vec<(u32, Obj, Obj)>,
    pub localvarinfos: Vec<(Obj, u32, u32, u32)>,
    pub lineinfos: Vec<(u32, u32)>,
    pub defaultparams: Vec<u32>,
    pub instructions: Vec<Insn>,
    pub functions: Vec<Func>,
    pub stacksize: u32,
    pub bgenerator: u8,
    pub varparams: u8,
}

struct Rd<'a> {
    d: &'a [u8],
    o: usize,
}

impl Rd<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let s = self.d.get(self.o..self.o + n).ok_or_else(|| format!("unpack requires {n} bytes at {:#x}", self.o))?;
        self.o += n;
        Ok(s)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn tag(&mut self, t: &[u8; 4]) -> Result<(), String> {
        let got = self.d.get(self.o..self.o + 4).unwrap_or(&[]);
        if got != t {
            return Err(format!("expected {:?} at {:#x}, got {:?}", String::from_utf8_lossy(t), self.o, got));
        }
        self.o += 4;
        Ok(())
    }
    fn obj(&mut self) -> Result<Obj, String> {
        let t = self.u32()?;
        let val = match t {
            OT_STRING => {
                let n = self.u32()? as usize;
                let end = (self.o + n).min(self.d.len());
                let s = String::from_utf8_lossy(&self.d[self.o.min(end)..end]).into_owned();
                self.o += n;
                Val::Str(s)
            }
            OT_INTEGER => Val::Int(self.u32()? as i32),
            OT_FLOAT => Val::Float(f32::from_bits(self.u32()?) as f64),
            OT_BOOL => Val::Bool(self.u32()?),
            OT_NULL => Val::Null,
            _ => return Err(format!("object type {t:#x} at {:#x}", self.o - 4)),
        };
        Ok(Obj { ty: t, val })
    }
}

fn read_func(r: &mut Rd) -> Result<Func, String> {
    r.tag(PART)?;
    let sourcename = r.obj()?;
    let name = r.obj()?;
    r.tag(PART)?;
    let mut n = [0usize; 8];
    for x in &mut n {
        *x = r.u32()? as usize;
    }
    let [nlit, npar, nout, nloc, nline, ndef, nins, nfun] = n;
    r.tag(PART)?;
    let literals = (0..nlit).map(|_| r.obj()).collect::<Result<_, _>>()?;
    r.tag(PART)?;
    let parameters = (0..npar).map(|_| r.obj()).collect::<Result<_, _>>()?;
    r.tag(PART)?;
    let mut outervalues = Vec::with_capacity(nout);
    for _ in 0..nout {
        outervalues.push((r.u32()?, r.obj()?, r.obj()?));
    }
    r.tag(PART)?;
    let mut localvarinfos = Vec::with_capacity(nloc);
    for _ in 0..nloc {
        localvarinfos.push((r.obj()?, r.u32()?, r.u32()?, r.u32()?));
    }
    r.tag(PART)?;
    let mut lineinfos = Vec::with_capacity(nline);
    for _ in 0..nline {
        lineinfos.push((r.u32()?, r.u32()?));
    }
    r.tag(PART)?;
    let defaultparams = (0..ndef).map(|_| r.u32()).collect::<Result<_, _>>()?;
    r.tag(PART)?;
    let mut instructions = Vec::with_capacity(nins);
    for _ in 0..nins {
        let b = r.take(8)?;
        instructions.push(Insn { arg1: i32::from_le_bytes(b[0..4].try_into().unwrap()), op: b[4], arg0: b[5], arg2: b[6], arg3: b[7] });
    }
    r.tag(PART)?;
    let functions = (0..nfun).map(|_| read_func(r)).collect::<Result<_, _>>()?;
    let stacksize = r.u32()?;
    let bgenerator = r.u8()?;
    let varparams = r.u8()?;
    Ok(Func {
        sourcename,
        name,
        literals,
        parameters,
        outervalues,
        localvarinfos,
        lineinfos,
        defaultparams,
        instructions,
        functions,
        stacksize,
        bgenerator,
        varparams,
    })
}

pub fn parse(data: &[u8]) -> Result<Func, String> {
    if data.len() < 2 || data[..2] != [0xFA, 0xFA] {
        return Err("not a cnut".into());
    }
    let mut r = Rd { d: data, o: 2 };
    r.tag(HEAD)?;
    if r.u32()? != 1 {
        return Err("SQChar size != 1".into());
    }
    let f = read_func(&mut r)?;
    r.tag(TAIL)?;
    if r.o != data.len() {
        return Err(format!("trailing data at {:#x}", r.o));
    }
    Ok(f)
}

fn put_obj(o: &Obj, out: &mut Vec<u8>) {
    out.extend_from_slice(&o.ty.to_le_bytes());
    match o.ty {
        OT_STRING => {
            let s = match &o.val {
                Val::Str(s) => s.clone(),
                other => Obj { ty: OT_INTEGER, val: other.clone() }.value_str(),
            };
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        OT_INTEGER => {
            let v = if let Val::Int(i) = o.val { i } else { 0 };
            out.extend_from_slice(&v.to_le_bytes());
        }
        OT_FLOAT => {
            let v = if let Val::Float(f) = o.val { f as f32 } else { 0.0 };
            out.extend_from_slice(&v.to_le_bytes());
        }
        OT_BOOL => {
            let v = match o.val {
                Val::Bool(b) => u32::from(b != 0),
                _ => 0,
            };
            out.extend_from_slice(&v.to_le_bytes());
        }
        _ => {}
    }
}

fn build_func(f: &Func, out: &mut Vec<u8>) {
    out.extend_from_slice(PART);
    put_obj(&f.sourcename, out);
    put_obj(&f.name, out);
    out.extend_from_slice(PART);
    for n in [f.literals.len(), f.parameters.len(), f.outervalues.len(), f.localvarinfos.len(), f.lineinfos.len(), f.defaultparams.len(), f.instructions.len(), f.functions.len()] {
        out.extend_from_slice(&(n as u32).to_le_bytes());
    }
    out.extend_from_slice(PART);
    f.literals.iter().for_each(|o| put_obj(o, out));
    out.extend_from_slice(PART);
    f.parameters.iter().for_each(|o| put_obj(o, out));
    out.extend_from_slice(PART);
    for (t, s, n) in &f.outervalues {
        out.extend_from_slice(&t.to_le_bytes());
        put_obj(s, out);
        put_obj(n, out);
    }
    out.extend_from_slice(PART);
    for (n, p, a, b) in &f.localvarinfos {
        put_obj(n, out);
        for v in [p, a, b] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out.extend_from_slice(PART);
    for (a, b) in &f.lineinfos {
        out.extend_from_slice(&a.to_le_bytes());
        out.extend_from_slice(&b.to_le_bytes());
    }
    out.extend_from_slice(PART);
    for d in &f.defaultparams {
        out.extend_from_slice(&d.to_le_bytes());
    }
    out.extend_from_slice(PART);
    for i in &f.instructions {
        out.extend_from_slice(&i.arg1.to_le_bytes());
        out.extend_from_slice(&[i.op, i.arg0, i.arg2, i.arg3]);
    }
    out.extend_from_slice(PART);
    for g in &f.functions {
        build_func(g, out);
    }
    out.extend_from_slice(&f.stacksize.to_le_bytes());
    out.push(f.bgenerator);
    out.push(f.varparams);
}

/// Serialises back to `.cnut` bytes (identical for an unchanged parse).
pub fn build(f: &Func) -> Vec<u8> {
    let mut out = vec![0xFA, 0xFA];
    out.extend_from_slice(HEAD);
    out.extend_from_slice(&1u32.to_le_bytes());
    build_func(f, &mut out);
    out.extend_from_slice(TAIL);
    out
}

/// Python list indexing: negative indexes count from the end; `None` when out of range.
fn py_index<T>(v: &[T], i: i64) -> Option<&T> {
    let i = if i < 0 { i + v.len() as i64 } else { i };
    if i < 0 { None } else { v.get(i as usize) }
}

/// The annotated listing (`sqbin.disasm`).
pub fn disasm(f: &Func, indent: &str) -> Result<String, String> {
    let params = f.parameters.iter().map(|p| p.value_repr()).collect::<Vec<_>>().join(", ");
    let source = if f.sourcename.ty != OT_NULL { f.sourcename.value_repr() } else { "null".into() };
    let mut out = vec![format!(
        "{indent}function {}({params}) /* stack={} bgen={} varp={} source={source} */ {{",
        f.name.repr(),
        f.stacksize,
        f.bgenerator,
        f.varparams
    )];
    if !f.outervalues.is_empty() {
        let items: Vec<String> = f.outervalues.iter().map(|(t, s, n)| format!("({t}, {}, {})", s.value_repr(), n.value_repr())).collect();
        out.push(format!("{indent}  // Outervalues: [{}]", items.join(", ")));
    }
    if !f.lineinfos.is_empty() {
        let items: Vec<String> = f.lineinfos.iter().map(|(a, b)| format!("({a}, {b})")).collect();
        out.push(format!("{indent}  // Lineinfos: [{}]", items.join(", ")));
    }
    if !f.defaultparams.is_empty() {
        let items: Vec<String> = f.defaultparams.iter().map(|d| d.to_string()).collect();
        out.push(format!("{indent}  // Defaultparams: [{}]", items.join(", ")));
    }
    if !f.literals.is_empty() {
        out.push(format!("{indent}  // Literals ({}):", f.literals.len()));
        for (k, o) in f.literals.iter().enumerate() {
            out.push(format!("{indent}  //   lit[{k:2}] = {:#010x}:{}", o.ty, o.value_repr()));
        }
    }
    if !f.localvarinfos.is_empty() {
        out.push(format!("{indent}  // Local variables:"));
        for (n, p, a, b) in &f.localvarinfos {
            out.push(format!("{indent}  //   var {} (slot {p}, ops {a}..{b})", n.value_str()));
        }
    }
    out.push(format!("{indent}  // Bytecode instructions:"));
    let (load, prepcallk, getk, dload, closure) = (op("LOAD"), op("PREPCALLK"), op("GETK"), op("DLOAD"), op("CLOSURE"));
    for (k, i) in f.instructions.iter().enumerate() {
        let a1 = i.arg1 as i64;
        let note = if (i.op == load || i.op == prepcallk || i.op == getk) && a1 >= 0 && (a1 as usize) < f.literals.len() {
            format!("  // lit: {}", f.literals[a1 as usize].repr())
        } else if i.op == dload && (i.arg3 as usize) < f.literals.len() {
            let first = py_index(&f.literals, a1).ok_or("list index out of range")?;
            format!("  // lit: {}, {}", first.repr(), f.literals[i.arg3 as usize].repr())
        } else if i.op == closure && a1 >= 0 && (a1 as usize) < f.functions.len() {
            format!("  // closure: {}", f.functions[a1 as usize].name.repr())
        } else {
            String::new()
        };
        out.push(format!("{indent}  [{k:4}] {}{note}", i.repr()));
    }
    for g in &f.functions {
        out.push(String::new());
        out.push(disasm(g, &format!("{indent}  "))?);
    }
    out.push(format!("{indent}}}"));
    Ok(out.join("\n"))
}

// ---------------------------------------------------------------------------------------------- assembler

/// A value read with `ast.literal_eval` (or the raw text when that failed).
#[derive(Clone, Debug, PartialEq)]
pub enum PyLit {
    None,
    Bool(bool),
    Int(i128),
    Float(f64),
    Str(String),
    List(Vec<PyLit>),
    Tuple(Vec<PyLit>),
}

impl PyLit {
    fn type_name(&self) -> &'static str {
        match self {
            PyLit::None => "NoneType",
            PyLit::Bool(_) => "bool",
            PyLit::Int(_) => "int",
            PyLit::Float(_) => "float",
            PyLit::Str(_) => "str",
            PyLit::List(_) => "list",
            PyLit::Tuple(_) => "tuple",
        }
    }
    /// `repr(value)`
    pub fn repr(&self) -> String {
        match self {
            PyLit::None => "None".into(),
            PyLit::Bool(b) => if *b { "True" } else { "False" }.into(),
            PyLit::Int(i) => i.to_string(),
            PyLit::Float(f) => float_repr(*f),
            PyLit::Str(s) => str_repr(s),
            PyLit::List(v) => format!("[{}]", v.iter().map(|x| x.repr()).collect::<Vec<_>>().join(", ")),
            PyLit::Tuple(v) if v.len() == 1 => format!("({},)", v[0].repr()),
            PyLit::Tuple(v) => format!("({})", v.iter().map(|x| x.repr()).collect::<Vec<_>>().join(", ")),
        }
    }
    /// `str(value)`
    pub fn str(&self) -> String {
        match self {
            PyLit::Str(s) => s.clone(),
            other => other.repr(),
        }
    }
    fn truthy(&self) -> bool {
        match self {
            PyLit::None => false,
            PyLit::Bool(b) => *b,
            PyLit::Int(i) => *i != 0,
            PyLit::Float(f) => *f != 0.0,
            PyLit::Str(s) => !s.is_empty(),
            PyLit::List(v) | PyLit::Tuple(v) => !v.is_empty(),
        }
    }
    /// `int(value)` (None -> 0, as `sqbin._obj` does)
    fn to_int(&self) -> Result<i128, String> {
        match self {
            PyLit::None => Ok(0),
            PyLit::Bool(b) => Ok(*b as i128),
            PyLit::Int(i) => Ok(*i),
            PyLit::Float(f) if f.is_nan() => Err("cannot convert float NaN to integer".into()),
            PyLit::Float(f) if f.is_infinite() => Err("cannot convert float infinity to integer".into()),
            PyLit::Float(f) => Ok(f.trunc() as i128),
            PyLit::Str(s) => crate::level_tools::py_int(s).map(|v| v as i128).ok_or_else(|| format!("invalid literal for int() with base 10: {}", str_repr(s))),
            other => Err(format!("int() argument must be a string, a bytes-like object or a real number, not '{}'", other.type_name())),
        }
    }
    /// `float(value)` (None -> 0.0)
    fn to_float(&self) -> Result<f64, String> {
        match self {
            PyLit::None => Ok(0.0),
            PyLit::Bool(b) => Ok(*b as i32 as f64),
            PyLit::Int(i) => Ok(*i as f64),
            PyLit::Float(f) => Ok(*f),
            PyLit::Str(s) => crate::level_tools::py_float(s).ok_or_else(|| format!("could not convert string to float: {}", str_repr(s))),
            other => Err(format!("float() argument must be a string or a real number, not '{}'", other.type_name())),
        }
    }
}

const MALFORMED: &str = "malformed node or string";

/// `ast.literal_eval` for the literals the listing holds: numbers, strings, None / True / False, lists, tuples.
pub fn literal_eval(text: &str) -> Result<PyLit, String> {
    struct P {
        c: Vec<char>,
        i: usize,
    }
    impl P {
        fn ws(&mut self) {
            while self.i < self.c.len() && matches!(self.c[self.i], ' ' | '\t' | '\x0c') {
                self.i += 1;
            }
        }
        fn peek(&self) -> Option<char> {
            self.c.get(self.i).copied()
        }
        fn value(&mut self) -> Result<PyLit, String> {
            self.ws();
            let Some(ch) = self.peek() else { return Err("invalid syntax".into()) };
            match ch {
                '[' | '(' => {
                    let close = if ch == '[' { ']' } else { ')' };
                    self.i += 1;
                    let mut items = vec![];
                    let mut trailing_comma = false;
                    loop {
                        self.ws();
                        if self.peek() == Some(close) {
                            self.i += 1;
                            break;
                        }
                        items.push(self.value()?);
                        self.ws();
                        match self.peek() {
                            Some(',') => {
                                self.i += 1;
                                trailing_comma = true;
                            }
                            Some(c) if c == close => {
                                self.i += 1;
                                trailing_comma = false;
                                break;
                            }
                            _ => return Err("invalid syntax".into()),
                        }
                    }
                    if ch == '[' {
                        Ok(PyLit::List(items))
                    } else if items.len() == 1 && !trailing_comma {
                        Ok(items.pop().unwrap())
                    } else {
                        Ok(PyLit::Tuple(items))
                    }
                }
                '\'' | '"' => {
                    let mut s = self.string()?;
                    // adjacent literals concatenate
                    loop {
                        self.ws();
                        match self.peek() {
                            Some('\'') | Some('"') => s.push_str(&self.string()?),
                            _ => break,
                        }
                    }
                    Ok(PyLit::Str(s))
                }
                '-' | '+' => {
                    self.i += 1;
                    let v = self.value()?;
                    let neg = ch == '-';
                    match v {
                        PyLit::Int(i) => Ok(PyLit::Int(if neg { -i } else { i })),
                        PyLit::Float(f) => Ok(PyLit::Float(if neg { -f } else { f })),
                        PyLit::Bool(b) => Ok(PyLit::Int(if neg { -(b as i128) } else { b as i128 })),
                        _ => Err(MALFORMED.into()),
                    }
                }
                c if c.is_ascii_digit() || c == '.' => self.number(),
                c if c.is_alphabetic() || c == '_' => {
                    let start = self.i;
                    while self.i < self.c.len() && (self.c[self.i].is_alphanumeric() || self.c[self.i] == '_') {
                        self.i += 1;
                    }
                    let w: String = self.c[start..self.i].iter().collect();
                    match w.as_str() {
                        "None" => Ok(PyLit::None),
                        "True" => Ok(PyLit::Bool(true)),
                        "False" => Ok(PyLit::Bool(false)),
                        _ => Err(MALFORMED.into()),
                    }
                }
                _ => Err("invalid syntax".into()),
            }
        }
        fn number(&mut self) -> Result<PyLit, String> {
            let start = self.i;
            if self.peek() == Some('0') && matches!(self.c.get(self.i + 1), Some('x') | Some('X')) {
                self.i += 2;
                while self.i < self.c.len() && (self.c[self.i].is_ascii_hexdigit() || self.c[self.i] == '_') {
                    self.i += 1;
                }
                let t: String = self.c[start + 2..self.i].iter().filter(|&&c| c != '_').collect();
                return i128::from_str_radix(&t, 16).map(PyLit::Int).map_err(|_| "invalid syntax".to_string());
            }
            let mut float = false;
            while self.i < self.c.len() {
                let c = self.c[self.i];
                if c.is_ascii_digit() || c == '_' {
                    self.i += 1;
                } else if c == '.' {
                    float = true;
                    self.i += 1;
                } else if c == 'e' || c == 'E' {
                    float = true;
                    self.i += 1;
                    if matches!(self.peek(), Some('+') | Some('-')) {
                        self.i += 1;
                    }
                } else {
                    break;
                }
            }
            let t: String = self.c[start..self.i].iter().filter(|&&c| c != '_').collect();
            if float {
                t.parse::<f64>().map(PyLit::Float).map_err(|_| "invalid syntax".to_string())
            } else {
                t.parse::<i128>().map(PyLit::Int).map_err(|_| "invalid syntax".to_string())
            }
        }
        fn string(&mut self) -> Result<String, String> {
            let q = self.c[self.i];
            self.i += 1;
            let mut out = String::new();
            loop {
                let Some(c) = self.peek() else { return Err("unterminated string literal".into()) };
                self.i += 1;
                if c == q {
                    return Ok(out);
                }
                if c == '\n' {
                    return Err("unterminated string literal".into());
                }
                if c != '\\' {
                    out.push(c);
                    continue;
                }
                let Some(e) = self.peek() else { return Err("unterminated string literal".into()) };
                self.i += 1;
                let hex = |p: &mut P, n: usize| -> Result<char, String> {
                    let digits: String = p.c.get(p.i..p.i + n).map(|s| s.iter().collect()).unwrap_or_default();
                    if digits.chars().count() != n || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
                        return Err("truncated escape".into());
                    }
                    p.i += n;
                    char::from_u32(u32::from_str_radix(&digits, 16).unwrap()).ok_or_else(|| "illegal Unicode character".to_string())
                };
                match e {
                    '\\' => out.push('\\'),
                    '\'' => out.push('\''),
                    '"' => out.push('"'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'a' => out.push('\x07'),
                    'b' => out.push('\x08'),
                    'f' => out.push('\x0c'),
                    'v' => out.push('\x0b'),
                    '\n' => {}
                    'x' => out.push(hex(self, 2)?),
                    'u' => out.push(hex(self, 4)?),
                    'U' => out.push(hex(self, 8)?),
                    '0'..='7' => {
                        let mut v = e.to_digit(8).unwrap();
                        for _ in 0..2 {
                            match self.peek().and_then(|c| c.to_digit(8)) {
                                Some(d) => {
                                    v = v * 8 + d;
                                    self.i += 1;
                                }
                                None => break,
                            }
                        }
                        out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
                    }
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            }
        }
    }
    let mut p = P { c: text.trim_matches(|c: char| c == ' ' || c == '\t').chars().collect(), i: 0 };
    let v = p.value()?;
    p.ws();
    if p.i != p.c.len() {
        return Err("invalid syntax".into());
    }
    Ok(v)
}

/// One function of a listing before packing (values as Python holds them, checked like `struct.pack`).
#[derive(Clone, Debug, Default)]
pub struct AsmFunc {
    pub sourcename: Option<PyLit>,
    pub name: Option<String>,
    pub literals: Vec<(i128, PyLit)>,
    pub parameters: Vec<PyLit>,
    pub outervalues: Vec<(PyLit, PyLit, PyLit)>,
    pub localvarinfos: Vec<(String, i128, i128, i128)>,
    pub lineinfos: Vec<Vec<PyLit>>,
    pub defaultparams: Vec<PyLit>,
    /// op, arg0, arg1, arg2, arg3
    pub instructions: Vec<[i128; 5]>,
    pub functions: Vec<AsmFunc>,
    pub stacksize: i128,
    pub bgenerator: i128,
    pub varparams: i128,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn skip_ws(c: &[char], mut i: usize) -> usize {
    while i < c.len() && c[i].is_whitespace() {
        i += 1;
    }
    i
}

fn digits_at(c: &[char], i: usize) -> Option<(i128, usize)> {
    let mut j = i;
    while j < c.len() && c[j].is_ascii_digit() {
        j += 1;
    }
    if j == i {
        return None;
    }
    let s: String = c[i..j].iter().collect();
    s.parse().ok().map(|v| (v, j))
}

fn sdigits_at(c: &[char], i: usize) -> Option<(i128, usize)> {
    if c.get(i) == Some(&'-') {
        digits_at(c, i + 1).map(|(v, j)| (-v, j))
    } else {
        digits_at(c, i)
    }
}

fn find_all(c: &[char], pat: &str) -> Vec<usize> {
    let p: Vec<char> = pat.chars().collect();
    (0..c.len()).filter(|&i| c[i..].starts_with(&p)).collect()
}

/// `re.search(r"function\s+(?:'([^']*)'|\"([^\"]*)\"|(\w+)|null)\s*\((.*?)\)", hdr)` -> (name, params)
fn header_name(c: &[char]) -> Option<(String, String)> {
    for s in find_all(c, "function") {
        let p0 = s + 8;
        let p = skip_ws(c, p0);
        if p == p0 {
            continue;
        }
        let try_rest = |name: String, after: usize| -> Option<(String, String)> {
            let q = skip_ws(c, after);
            if c.get(q) != Some(&'(') {
                return None;
            }
            let close = (q + 1..c.len()).find(|&k| c[k] == ')')?;
            if c[q + 1..close].contains(&'\n') {
                return None;
            }
            Some((name, c[q + 1..close].iter().collect()))
        };
        let mut found = None;
        if let Some(&qc) = c.get(p) {
            if qc == '\'' || qc == '"' {
                if let Some(end) = (p + 1..c.len()).find(|&k| c[k] == qc) {
                    found = try_rest(c[p + 1..end].iter().collect(), end + 1);
                }
            } else if is_word(qc) {
                let mut j = p;
                while j < c.len() && is_word(c[j]) {
                    j += 1;
                }
                found = try_rest(c[p..j].iter().collect(), j);
            }
        }
        if found.is_some() {
            return found;
        }
    }
    None
}

fn search_num(c: &[char], key: &str) -> Option<i128> {
    let k = key.chars().count();
    find_all(c, key).into_iter().find_map(|i| digits_at(c, i + k).map(|(v, _)| v))
}

/// `re.search(r"source=(?:'([^']*)'|\"([^\"]*)\"|null)", hdr)` -> the text after `=`
fn search_source(c: &[char]) -> Option<String> {
    for i in find_all(c, "source=") {
        let p = i + 7;
        match c.get(p) {
            Some(&q) if q == '\'' || q == '"' => {
                if let Some(end) = (p + 1..c.len()).find(|&k| c[k] == q) {
                    return Some(c[p..=end].iter().collect());
                }
            }
            _ => {
                if c[p..].starts_with(&['n', 'u', 'l', 'l']) {
                    return Some("null".into());
                }
            }
        }
    }
    None
}

/// `var\s+(\w+)\s+\(slot\s+(\d+),\s+ops\s+(\d+)\.\.(\d+)\)` (re.search)
fn var_line(c: &[char]) -> Option<(String, i128, i128, i128)> {
    for s in find_all(c, "var") {
        let m = (|| {
            let mut i = s + 3;
            let j = skip_ws(c, i);
            if j == i {
                return None;
            }
            i = j;
            let start = i;
            while i < c.len() && is_word(c[i]) {
                i += 1;
            }
            if i == start {
                return None;
            }
            let name: String = c[start..i].iter().collect();
            let j = skip_ws(c, i);
            if j == i || c.get(j) != Some(&'(') {
                return None;
            }
            if !c[j + 1..].starts_with(&['s', 'l', 'o', 't']) {
                return None;
            }
            i = j + 5;
            let j = skip_ws(c, i);
            if j == i {
                return None;
            }
            let (slot, i2) = digits_at(c, j)?;
            if c.get(i2) != Some(&',') {
                return None;
            }
            let i3 = skip_ws(c, i2 + 1);
            if i3 == i2 + 1 || !c[i3..].starts_with(&['o', 'p', 's']) {
                return None;
            }
            let i4 = skip_ws(c, i3 + 3);
            if i4 == i3 + 3 {
                return None;
            }
            let (a, i5) = digits_at(c, i4)?;
            if !c[i5..].starts_with(&['.', '.']) {
                return None;
            }
            let (b, i6) = digits_at(c, i5 + 2)?;
            if c.get(i6) != Some(&')') {
                return None;
            }
            Some((name, slot, a, b))
        })();
        if m.is_some() {
            return m;
        }
    }
    None
}

/// `re.match(r"\[\s*\d+\]\s+([A-Z0-9_]+)\s+(-?\d+)\s+(-?\d+)\s+(-?\d+)\s+(-?\d+)", line)`
fn insn_line(c: &[char]) -> Option<(String, [i128; 4])> {
    if c.first() != Some(&'[') {
        return None;
    }
    let i = skip_ws(c, 1);
    let (_, i) = digits_at(c, i)?;
    if c.get(i) != Some(&']') {
        return None;
    }
    let j = skip_ws(c, i + 1);
    if j == i + 1 {
        return None;
    }
    let mut k = j;
    while k < c.len() && (c[k].is_ascii_uppercase() || c[k].is_ascii_digit() || c[k] == '_') {
        k += 1;
    }
    if k == j {
        return None;
    }
    let name: String = c[j..k].iter().collect();
    let mut args = [0i128; 4];
    let mut p = k;
    for a in &mut args {
        let q = skip_ws(c, p);
        if q == p {
            return None;
        }
        let (v, r) = sdigits_at(c, q)?;
        *a = v;
        p = r;
    }
    Some((name, args))
}

/// `re.search(r"lit\[\s*\d+\]\s*=\s*(?:(0x[0-9a-fA-F]+):)?(.*)", line)` -> (type text, value part)
fn lit_line(c: &[char]) -> Option<(Option<String>, String)> {
    for s in find_all(c, "lit[") {
        let i = skip_ws(c, s + 4);
        let Some((_, i)) = digits_at(c, i) else { continue };
        if c.get(i) != Some(&']') {
            continue;
        }
        let i = skip_ws(c, i + 1);
        if c.get(i) != Some(&'=') {
            continue;
        }
        let i = skip_ws(c, i + 1);
        let mut ty = None;
        let mut rest = i;
        if c.get(i) == Some(&'0') && c.get(i + 1) == Some(&'x') {
            let mut k = i + 2;
            while k < c.len() && c[k].is_ascii_hexdigit() {
                k += 1;
            }
            if k > i + 2 && c.get(k) == Some(&':') {
                ty = Some(c[i..k].iter().collect());
                rest = k + 1;
            }
        }
        let val: String = c[rest..].iter().take_while(|&&ch| ch != '\n').collect();
        return Some((ty, val));
    }
    None
}

fn after_colon(line: &str) -> &str {
    line.split_once(':').map(|(_, b)| b.trim()).unwrap_or("")
}

/// `sqbin.assemble_nut`: the annotated listing back into a function tree (not packed yet).
pub fn assemble_nut(text: &str) -> Result<AsmFunc, String> {
    let lines: Vec<String> = crate::level_tools::py_splitlines(text).into_iter().map(|s| s.to_string()).collect();
    let mut idx = 0usize;
    parse_asm_func(&lines, &mut idx)
}

fn parse_asm_func(lines: &[String], idx: &mut usize) -> Result<AsmFunc, String> {
    while *idx < lines.len() && !lines[*idx].trim().starts_with("function") {
        *idx += 1;
    }
    if *idx >= lines.len() {
        return Err("Expected function definition".into());
    }
    let hdr: Vec<char> = lines[*idx].trim().chars().collect();
    *idx += 1;
    let (fname, params_str) = header_name(&hdr).ok_or("'NoneType' object has no attribute 'group'")?;
    let params_str = params_str.trim().to_string();
    let stacksize = search_num(&hdr, "stack=").unwrap_or(10);
    let bgen = search_num(&hdr, "bgen=").unwrap_or(0);
    let varp = search_num(&hdr, "varp=").unwrap_or(0);
    let sourcename = match search_source(&hdr) {
        None => Some(PyLit::Str(String::new())),
        Some(raw) if raw == "null" => None,
        Some(raw) => Some(literal_eval(&raw)?),
    };
    let mut parameters = vec![];
    if !params_str.is_empty() {
        for p in params_str.split(',') {
            let p = p.trim();
            if !p.is_empty() {
                let quoted = (p.starts_with('\'') && p.ends_with('\'')) || (p.starts_with('"') && p.ends_with('"'));
                parameters.push(if quoted { literal_eval(p)? } else { PyLit::Str(p.to_string()) });
            }
        }
    }
    let mut func = AsmFunc {
        sourcename,
        name: if !fname.is_empty() && fname != "null" { Some(fname) } else { None },
        stacksize,
        bgenerator: bgen,
        varparams: varp,
        parameters,
        ..Default::default()
    };
    while *idx < lines.len() {
        let line = lines[*idx].trim().to_string();
        if line.starts_with("function") {
            func.functions.push(parse_asm_func(lines, idx)?);
            continue;
        }
        *idx += 1;
        if line == "}" {
            break;
        }
        let lc: Vec<char> = line.chars().collect();
        if line.starts_with("// Outervalues:") {
            let v = literal_eval(after_colon(&line))?;
            let items = match v {
                PyLit::List(v) | PyLit::Tuple(v) => v,
                other => return Err(format!("'{}' object is not iterable", other.type_name())),
            };
            func.outervalues = items
                .into_iter()
                .map(|it| match it {
                    PyLit::List(v) | PyLit::Tuple(v) if v.len() >= 3 => Ok((v[0].clone(), v[1].clone(), v[2].clone())),
                    PyLit::List(_) | PyLit::Tuple(_) => Err("tuple index out of range".to_string()),
                    other => Err(format!("'{}' object is not subscriptable", other.type_name())),
                })
                .collect::<Result<_, _>>()?;
        } else if line.starts_with("// Lineinfos:") {
            let v = literal_eval(after_colon(&line))?;
            let items = match v {
                PyLit::List(v) | PyLit::Tuple(v) => v,
                other => return Err(format!("'{}' object is not iterable", other.type_name())),
            };
            func.lineinfos = items
                .into_iter()
                .map(|it| match it {
                    PyLit::List(v) | PyLit::Tuple(v) => Ok(v),
                    PyLit::Str(s) => Ok(s.chars().map(|c| PyLit::Str(c.to_string())).collect()),
                    other => Err(format!("'{}' object is not iterable", other.type_name())),
                })
                .collect::<Result<_, _>>()?;
        } else if line.starts_with("// Defaultparams:") {
            func.defaultparams = match literal_eval(after_colon(&line))? {
                PyLit::List(v) | PyLit::Tuple(v) => v,
                PyLit::Str(s) => s.chars().map(|c| PyLit::Str(c.to_string())).collect(),
                other => return Err(format!("'{}' object is not iterable", other.type_name())),
            };
        } else if line.starts_with("//   lit[") {
            if let Some((ty, val)) = lit_line(&lc) {
                let val = val.trim();
                let (lt, lv) = match ty {
                    Some(t) => {
                        let ty = i128::from_str_radix(&t[2..], 16).unwrap_or(0);
                        (ty, literal_eval(val).unwrap_or_else(|_| PyLit::Str(val.to_string())))
                    }
                    None => {
                        if val == "null" {
                            (OT_NULL as i128, PyLit::None)
                        } else if ["True", "true", "False", "false"].contains(&val) {
                            (OT_BOOL as i128, PyLit::Int((val.to_lowercase() == "true") as i128))
                        } else if (val.starts_with('\'') && val.ends_with('\'')) || (val.starts_with('"') && val.ends_with('"')) {
                            (OT_STRING as i128, literal_eval(val)?)
                        } else if val.contains('.') {
                            let f = crate::level_tools::py_float(val).ok_or_else(|| format!("could not convert string to float: {}", str_repr(val)))?;
                            (OT_FLOAT as i128, PyLit::Float(f))
                        } else {
                            match crate::level_tools::py_int(val) {
                                Some(i) => (OT_INTEGER as i128, PyLit::Int(i as i128)),
                                None => (OT_STRING as i128, PyLit::Str(val.to_string())),
                            }
                        }
                    }
                };
                func.literals.push((lt, lv));
            }
        } else if line.starts_with("//   var ") {
            if let Some(v) = var_line(&lc) {
                func.localvarinfos.push(v);
            }
        } else if line.starts_with('[') && line.contains(']')
            && let Some((name, a)) = insn_line(&lc) {
                let code = match OPS.iter().position(|o| *o == name) {
                    Some(p) => p as i128,
                    None => name.parse::<i128>().map_err(|_| format!("invalid literal for int() with base 10: {}", str_repr(&name)))?,
                };
                func.instructions.push([code, a[0], a[1], a[2], a[3]]);
            }
    }
    Ok(func)
}

const B_ERR: &str = "'B' format requires 0 <= number <= 255";
const I_ERR: &str = "'i' format requires -2147483648 <= number <= 2147483647";
const UI_ERR: &str = "'I' format requires 0 <= number <= 4294967295";

fn pk_u32(v: i128) -> Result<u32, String> {
    u32::try_from(v).map_err(|_| UI_ERR.to_string())
}
fn pk_i32(v: i128) -> Result<i32, String> {
    i32::try_from(v).map_err(|_| I_ERR.to_string())
}
fn pk_u8(v: i128) -> Result<u8, String> {
    u8::try_from(v).map_err(|_| B_ERR.to_string())
}
fn pk_int(v: &PyLit, f: fn(i128) -> Result<u32, String>) -> Result<u32, String> {
    match v {
        PyLit::Int(_) | PyLit::Bool(_) => f(v.to_int()?),
        other => Err(format!("required argument is not an integer (got {})", other.type_name())),
    }
}

/// `sqbin._obj` of a listing value: the checks `struct.pack` makes, in the same order.
fn pack_obj(ty: i128, v: Option<&PyLit>) -> Result<Obj, String> {
    let t = pk_u32(ty)?;
    let none = PyLit::None;
    let v = v.unwrap_or(&none);
    let val = match t {
        OT_STRING => Val::Str(v.str()),
        OT_INTEGER => Val::Int(pk_i32(v.to_int()?)?),
        OT_FLOAT => {
            let f = v.to_float()?;
            let g = f as f32;
            if f.is_finite() && g.is_infinite() {
                return Err("float too large to pack with f format".into());
            }
            Val::Float(g as f64)
        }
        OT_BOOL => Val::Bool(v.truthy() as u32),
        _ => Val::Null,
    };
    Ok(Obj { ty: t, val })
}

/// `sqbin.build` of an assembled tree: the packed `Func`, or the first `struct.error` text.
pub fn pack_asm(f: &AsmFunc) -> Result<Func, String> {
    let sourcename = match &f.sourcename {
        Some(v) => pack_obj(OT_STRING as i128, Some(v))?,
        None => Obj { ty: OT_NULL, val: Val::Null },
    };
    let name = match &f.name {
        Some(n) => Obj { ty: OT_STRING, val: Val::Str(n.clone()) },
        None => Obj { ty: OT_NULL, val: Val::Null },
    };
    let literals = f.literals.iter().map(|(t, v)| pack_obj(*t, Some(v))).collect::<Result<Vec<_>, _>>()?;
    let parameters = f.parameters.iter().map(|v| pack_obj(OT_STRING as i128, Some(v))).collect::<Result<Vec<_>, _>>()?;
    let mut outervalues = vec![];
    for (t, s, n) in &f.outervalues {
        outervalues.push((pk_int(t, pk_u32)?, pack_obj(OT_STRING as i128, Some(s))?, pack_obj(OT_STRING as i128, Some(n))?));
    }
    let mut localvarinfos = vec![];
    for (n, p, a, b) in &f.localvarinfos {
        localvarinfos.push((Obj { ty: OT_STRING, val: Val::Str(n.clone()) }, pk_u32(*p)?, pk_u32(*a)?, pk_u32(*b)?));
    }
    let mut lineinfos = vec![];
    for li in &f.lineinfos {
        if li.len() != 2 {
            return Err(format!("pack expected 2 items for packing (got {})", li.len()));
        }
        lineinfos.push((pk_int(&li[0], pk_u32)?, pk_int(&li[1], pk_u32)?));
    }
    let defaultparams = f.defaultparams.iter().map(|d| pk_int(d, pk_u32)).collect::<Result<Vec<_>, _>>()?;
    let mut instructions = vec![];
    for [o, a0, a1, a2, a3] in &f.instructions {
        let arg1 = pk_i32(*a1)?;
        instructions.push(Insn { op: pk_u8(*o)?, arg0: pk_u8(*a0)?, arg1, arg2: pk_u8(*a2)?, arg3: pk_u8(*a3)? });
    }
    let functions = f.functions.iter().map(pack_asm).collect::<Result<Vec<_>, _>>()?;
    Ok(Func {
        sourcename,
        name,
        literals,
        parameters,
        outervalues,
        localvarinfos,
        lineinfos,
        defaultparams,
        instructions,
        functions,
        stacksize: pk_u32(f.stacksize)?,
        bgenerator: pk_u8(f.bgenerator)?,
        varparams: pk_u8(f.varparams)?,
    })
}
