//! Squirrel 2.2 decompiler: port of `tools/squirrel_decompile.py` (bytecode -> editable source).
//!
//! Python semantics the output depends on are kept: expression objects are shared and compared by
//! identity (`Rc::ptr_eq`), table/array literals and `seq` numbers are mutated in place, the pending
//! register map is an insertion-ordered dict, and the one set whose iteration order reaches the output
//! (registers that differ between an if's branches) is iterated in CPython's hash-table order.

use crate::cnut::{op, Func, Insn, Obj, Val, OPS, OT_BOOL, OT_FLOAT, OT_INTEGER, OT_NULL, OT_STRING};
use crate::json::{OrderedMap, Py};
use crate::pyrepr::general_prec;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const IND: &str = "    ";
const NOREG: i64 = 0xFF;

const KEYWORDS: [&str; 41] = [
    "while", "do", "if", "else", "break", "continue", "return", "null", "function", "local", "for", "foreach", "in", "typeof",
    "delegate", "clone", "switch", "case", "default", "this", "parent", "class", "extends", "constructor", "instanceof", "yield",
    "try", "catch", "throw", "resume", "true", "false", "static", "vargc", "vargv", "enum", "const", "__LINE__", "__FILE__",
    "", "",
];

const P_ASSIGN: u8 = 1;
const P_TERN: u8 = 2;
const P_OR: u8 = 3;
const P_AND: u8 = 4;
const P_BOR: u8 = 5;
const P_BXOR: u8 = 6;
const P_BAND: u8 = 7;
const P_EQ: u8 = 8;
const P_REL: u8 = 9;
const P_SHIFT: u8 = 10;
const P_ADD: u8 = 11;
const P_MUL: u8 = 12;
const P_UNARY: u8 = 13;
const P_POST: u8 = 14;
const P_PRIM: u8 = 15;

fn bin_prec(op: &str) -> u8 {
    match op {
        "||" => P_OR,
        "&&" => P_AND,
        "|" => P_BOR,
        "^" => P_BXOR,
        "&" => P_BAND,
        "==" | "!=" => P_EQ,
        "<" | "<=" | ">" | ">=" | "in" | "instanceof" => P_REL,
        "<<" | ">>" | ">>>" => P_SHIFT,
        "+" | "-" => P_ADD,
        "*" | "/" | "%" => P_MUL,
        _ => P_ASSIGN,
    }
}

fn is_ident(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
        && !KEYWORDS[..39].contains(&s)
}

/// `fmt_float`: the shortest `%.Ng` that packs back to the same float32, with `.0` when it looks integral.
pub fn fmt_float(v: f64) -> String {
    let bits = (v as f32).to_bits();
    let mut s = String::new();
    for p in 1..10 {
        s = general_prec(v, p);
        let back: f64 = match s.as_str() {
            "nan" => f64::NAN,
            "inf" => f64::INFINITY,
            "-inf" => f64::NEG_INFINITY,
            t => t.parse().unwrap_or(f64::NAN),
        };
        if (back as f32).to_bits() == bits {
            break;
        }
    }
    if !s.contains('e') && !s.contains('.') && !s.contains("inf") && !s.contains("nan") {
        s.push_str(".0");
    }
    s
}

pub fn fmt_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            c if c >= ' ' => out.push(c),
            c => out.push_str(&format!("\\x{:02x}", c as u32)),
        }
    }
    out.push('"');
    out
}

fn fmt_obj(o: &Obj) -> String {
    match (o.ty, &o.val) {
        (OT_STRING, Val::Str(s)) => fmt_string(s),
        (OT_INTEGER, Val::Int(i)) => i.to_string(),
        (OT_FLOAT, Val::Float(f)) => fmt_float(*f),
        (OT_BOOL, Val::Bool(b)) => (if *b != 0 { "true" } else { "false" }).into(),
        _ => "null".into(),
    }
}

// ------------------------------------------------------------------ expressions

#[derive(Clone, Debug, PartialEq)]
enum CV {
    None,
    Int(i64),
    Float(f64),
    Bool(u32),
    Str(String),
}

impl CV {
    fn as_str(&self) -> Option<&str> {
        if let CV::Str(s) = self { Some(s) } else { None }
    }
}

type X = Rc<Ex>;

struct Ex {
    seq: Cell<u64>,
    k: K,
}

enum K {
    Const { text: String, value: CV, kind: Option<u32> },
    Name(String),
    Reg { n: i64, defined: bool },
    Root,
    Member { obj: X, key: X, bare_ok: bool },
    ThisArg { obj: X, prec: u8 },
    Call { f: X, this: X, args: Vec<X> },
    Unary { op: String, e: X, se: bool },
    Postfix { op: String, e: X },
    Bin { op: String, a: X, b: X, se: bool, prec: u8 },
    Delegate { parent: X, table: X },
    Tern { c: X, a: X, b: X, se: bool },
    Vargc,
    Vargv(X),
    Closure(usize),
    Table(RefCell<Vec<(X, X)>>),
    Array(RefCell<Vec<X>>),
}

fn mk(k: K) -> X {
    Rc::new(Ex { seq: Cell::new(0), k })
}
fn konst(text: impl Into<String>, value: CV, kind: Option<u32>) -> X {
    mk(K::Const { text: text.into(), value, kind })
}
fn name(n: &str) -> X {
    mk(K::Name(n.to_string()))
}
fn reg(n: i64, defined: bool) -> X {
    mk(K::Reg { n, defined })
}
fn unary(op: &str, e: X, se: bool) -> X {
    mk(K::Unary { op: op.into(), e, se })
}
fn bin(op: &str, a: X, b: X, se: bool) -> X {
    let se = se || a.se() || b.se();
    mk(K::Bin { op: op.into(), prec: bin_prec(op), a, b, se })
}
fn const_of(o: &Obj) -> X {
    let value = match &o.val {
        Val::Null => CV::None,
        Val::Int(i) => CV::Int(*i as i64),
        Val::Float(f) => CV::Float(*f),
        Val::Bool(b) => CV::Bool(*b),
        Val::Str(s) => CV::Str(s.clone()),
    };
    konst(fmt_obj(o), value, Some(o.ty))
}

impl Ex {
    fn prec(&self) -> u8 {
        match &self.k {
            K::Member { .. } | K::Call { .. } | K::Postfix { .. } | K::Vargv(_) => P_POST,
            K::ThisArg { prec, .. } | K::Bin { prec, .. } => *prec,
            K::Unary { .. } => P_UNARY,
            K::Delegate { .. } => P_ASSIGN,
            K::Tern { .. } => P_TERN,
            _ => P_PRIM,
        }
    }
    fn se(&self) -> bool {
        match &self.k {
            K::Call { .. } | K::Postfix { .. } | K::Delegate { .. } => true,
            K::Unary { se, .. } | K::Bin { se, .. } | K::Tern { se, .. } => *se,
            _ => false,
        }
    }
    fn simple(&self) -> bool {
        matches!(self.k, K::Const { .. } | K::Name(_) | K::Reg { .. } | K::Root)
    }
    fn is_reg(&self) -> bool {
        matches!(self.k, K::Reg { .. })
    }
    fn kids(&self) -> Vec<X> {
        match &self.k {
            K::Member { obj, key, .. } => vec![obj.clone(), key.clone()],
            K::ThisArg { obj, .. } => vec![obj.clone()],
            K::Call { f, this, args } => [f.clone(), this.clone()].into_iter().chain(args.iter().cloned()).collect(),
            K::Unary { e, .. } | K::Postfix { e, .. } | K::Vargv(e) => vec![e.clone()],
            K::Bin { a, b, .. } => vec![a.clone(), b.clone()],
            K::Delegate { parent, table } => vec![parent.clone(), table.clone()],
            K::Tern { c, a, b, .. } => vec![c.clone(), a.clone(), b.clone()],
            K::Table(items) => items.borrow().iter().flat_map(|(k, v)| [k.clone(), v.clone()]).collect(),
            K::Array(items) => items.borrow().clone(),
            _ => vec![],
        }
    }
    fn ident_key(&self) -> Option<&str> {
        match &self.k {
            K::Const { value: CV::Str(s), kind: Some(OT_STRING), .. } if is_ident(s) => Some(s),
            _ => None,
        }
    }
}

fn wrap(e: &X, d: &FuncDecomp, ind: &str, need: u8) -> String {
    let s = render(e, d, ind);
    if e.prec() < need { format!("({s})") } else { s }
}

fn render(e: &X, d: &FuncDecomp, ind: &str) -> String {
    match &e.k {
        K::Const { text, .. } => text.clone(),
        K::Name(n) => n.clone(),
        K::Reg { n, .. } => format!("$r{n}"),
        K::Root => "::".into(),
        K::Member { obj, key, bare_ok } => {
            let ident = key.ident_key();
            if let Some(k) = ident {
                if matches!(obj.k, K::Root) {
                    return format!("::{k}");
                }
                if *bare_ok && matches!(&obj.k, K::Name(n) if n == "this") {
                    return k.to_string();
                }
            }
            let o = wrap(obj, d, ind, P_POST);
            match ident {
                Some(k) => format!("{o}.{k}"),
                None => format!("{o}[{}]", render(key, d, ind)),
            }
        }
        K::ThisArg { obj, .. } => render(obj, d, ind),
        K::Call { f, this, args } => {
            let a: Vec<String> = args.iter().map(|x| render(x, d, ind)).collect();
            if let (K::ThisArg { obj: tobj, .. }, K::Member { obj: fobj, .. }) = (&this.k, &f.k)
                && Rc::ptr_eq(fobj, tobj) {
                    return format!("{}({})", wrap(f, d, ind, P_POST), a.join(", "));
                }
            if matches!(&this.k, K::Name(n) if n == "this") {
                return format!("{}({})", wrap(f, d, ind, P_POST), a.join(", "));
            }
            let all: Vec<String> = std::iter::once(this).chain(args.iter()).map(|x| render(x, d, ind)).collect();
            format!("{}.call({})", wrap(f, d, ind, P_POST), all.join(", "))
        }
        K::Unary { op, e, .. } => {
            let mut s = wrap(e, d, ind, P_UNARY);
            if op.chars().last().is_some_and(|c| c.is_alphabetic()) {
                return format!("{op} {s}");
            }
            if s.starts_with(op.chars().next().unwrap()) && "-+".contains(op.as_str()) {
                s = format!("({s})");
            }
            format!("{op}{s}")
        }
        K::Postfix { op, e } => format!("{}{op}", wrap(e, d, ind, P_POST)),
        K::Bin { op, a, b, prec, .. } => {
            if *prec == P_ASSIGN {
                return format!("{} {op} {}", wrap(a, d, ind, P_TERN), wrap(b, d, ind, P_TERN));
            }
            let assoc = (op == "&&" || op == "||") && matches!(&b.k, K::Bin { op: bop, .. } if bop == op);
            format!("{} {op} {}", wrap(a, d, ind, *prec), wrap(b, d, ind, prec + if assoc { 0 } else { 1 }))
        }
        K::Delegate { parent, table } => format!("delegate {} : {}", wrap(parent, d, ind, P_TERN), wrap(table, d, ind, P_TERN)),
        K::Tern { c, a, b, .. } => format!("{} ? {} : {}", wrap(c, d, ind, P_OR), wrap(a, d, ind, P_TERN), wrap(b, d, ind, P_TERN)),
        K::Vargc => "vargc".into(),
        K::Vargv(i) => format!("vargv[{}]", render(i, d, ind)),
        K::Closure(idx) => d.render_closure(*idx, ind, None),
        K::Table(items) => {
            let items = items.borrow();
            if items.is_empty() {
                return "{}".into();
            }
            let inner = format!("{ind}{IND}");
            let mut lines = vec!["{".to_string()];
            for (k, v) in items.iter() {
                let key = k.ident_key();
                match (key, &v.k) {
                    (Some(key), K::Closure(idx)) if d.closure_name(*idx).as_deref() == Some(key) => {
                        lines.push(format!("{inner}{}", d.render_closure(*idx, &inner, Some(key))));
                    }
                    (Some(key), _) => lines.push(format!("{inner}{key} = {},", render(v, d, &inner))),
                    _ => lines.push(format!("{inner}[{}] = {},", render(k, d, &inner), render(v, d, &inner))),
                }
            }
            lines.push(format!("{ind}}}"));
            lines.join("\n")
        }
        K::Array(items) => format!("[{}]", items.borrow().iter().map(|x| render(x, d, ind)).collect::<Vec<_>>().join(", ")),
    }
}

// ------------------------------------------------------------------ statements

#[derive(Clone)]
enum Stmt {
    Expr(X),
    Local(String, Option<X>),
    Assign(X, String, X),
    Return(Option<X>),
    If(X, Vec<Stmt>, Vec<Stmt>),
    While(X, Vec<Stmt>),
    For(Option<Box<Stmt>>, Option<X>, Box<Stmt>, Vec<Stmt>),
    Switch(X, Vec<(Option<X>, Vec<Stmt>)>),
    Break,
    Continue,
    Asm(usize, usize, String),
    Comment(String),
    FuncDecl(usize),
}

struct Unstructured(String);
type R<T> = Result<T, Unstructured>;
fn fail<T>(m: impl Into<String>) -> R<T> {
    Err(Unstructured(m.into()))
}

/// Pending expression per temp register (a Python dict: insertion order, in-place updates).
#[derive(Clone, Default)]
struct State {
    regs: Vec<(i64, X)>,
}

impl State {
    fn get(&self, r: i64) -> Option<X> {
        self.regs.iter().find(|(k, _)| *k == r).map(|(_, v)| v.clone())
    }
    fn set(&mut self, r: i64, e: X) {
        match self.regs.iter_mut().find(|(k, _)| *k == r) {
            Some((_, v)) => *v = e,
            None => self.regs.push((r, e)),
        }
    }
    fn pop(&mut self, r: i64) -> Option<X> {
        let i = self.regs.iter().position(|(k, _)| *k == r)?;
        Some(self.regs.remove(i).1)
    }
    fn contains(&self, r: i64) -> bool {
        self.regs.iter().any(|(k, _)| *k == r)
    }
    fn keys(&self) -> Vec<i64> {
        self.regs.iter().map(|(k, _)| *k).collect()
    }
}

/// CPython 3.12 `set` of small ints, only for its iteration order.
struct PySet {
    table: Vec<Option<i64>>,
    fill: usize,
}

impl PySet {
    fn new() -> PySet {
        PySet { table: vec![None; 8], fill: 0 }
    }
    fn mask(&self) -> usize {
        self.table.len() - 1
    }
    fn insert_clean(table: &mut [Option<i64>], v: i64) {
        let mask = table.len() - 1;
        let mut perturb = v as u64;
        let mut i = (v as u64 as usize) & mask;
        loop {
            if table[i].is_none() {
                table[i] = Some(v);
                return;
            }
            if i + 9 <= mask {
                for j in 1..=9 {
                    if table[i + j].is_none() {
                        table[i + j] = Some(v);
                        return;
                    }
                }
            }
            perturb >>= 5;
            i = (i.wrapping_mul(5).wrapping_add(1).wrapping_add(perturb as usize)) & mask;
        }
    }
    fn resize(&mut self, minused: usize) {
        let mut size = 8;
        while size <= minused {
            size <<= 1;
        }
        let old = std::mem::replace(&mut self.table, vec![None; size]);
        for v in old.into_iter().flatten() {
            Self::insert_clean(&mut self.table, v);
        }
    }
    fn add(&mut self, v: i64) {
        let mask = self.mask();
        let mut perturb = v as u64;
        let mut i = (v as u64 as usize) & mask;
        loop {
            let probes = if i + 9 <= mask { 9 } else { 0 };
            for j in 0..=probes {
                match self.table[i + j] {
                    None => {
                        self.table[i + j] = Some(v);
                        self.fill += 1;
                        if self.fill * 5 >= mask * 3 {
                            let used = self.fill;
                            self.resize(if used > 50000 { used * 2 } else { used * 4 });
                        }
                        return;
                    }
                    Some(x) if x == v => return,
                    _ => {}
                }
            }
            perturb >>= 5;
            i = (i.wrapping_mul(5).wrapping_add(1).wrapping_add(perturb as usize)) & mask;
        }
    }
    /// `set(dict)`: one resize up front, then the keys in order.
    fn from_keys(keys: &[i64]) -> PySet {
        let mut s = PySet::new();
        if (s.fill + keys.len()) * 5 >= s.mask() * 3 {
            s.resize((s.fill + keys.len()) * 2);
        }
        for &k in keys {
            s.add(k);
        }
        s
    }
    fn iter(&self) -> Vec<i64> {
        self.table.iter().flatten().copied().collect()
    }
    /// `a | b`: copy of a (slot for slot when the sizes allow), then b's entries added in slot order.
    fn union(a: &PySet, b: &PySet) -> PySet {
        let mut r = PySet::new();
        Self::merge(&mut r, a);
        Self::merge(&mut r, b);
        r
    }
    fn merge(so: &mut PySet, other: &PySet) {
        if other.fill == 0 {
            return;
        }
        if (so.fill + other.fill) * 5 >= so.mask() * 3 {
            so.resize((so.fill + other.fill) * 2);
        }
        if so.fill == 0 && so.mask() == other.mask() {
            so.table = other.table.clone();
            so.fill = other.fill;
            return;
        }
        if so.fill == 0 {
            for v in other.iter() {
                Self::insert_clean(&mut so.table, v);
            }
            so.fill = other.fill;
            return;
        }
        for v in other.iter() {
            so.add(v);
        }
    }
}

fn insn_regs(i: &Insn) -> Option<(Vec<i64>, Vec<i64>)> {
    let (a0, a1, a2, a3) = (i.arg0 as i64, i.arg1 as i64, i.arg2 as i64, i.arg3 as i64);
    let n = OPS.get(i.op as usize).copied().unwrap_or("?");
    Some(match n {
        "LOAD" | "LOADINT" | "LOADFLOAT" | "LOADBOOL" | "LOADROOTTABLE" | "NEWTABLE" | "NEWARRAY" | "VARGC" | "CLOSURE" | "LOADFREEVAR" => (vec![], vec![a0]),
        "DLOAD" => (vec![], vec![a0, a2]),
        "MOVE" | "GETVARGV" | "GETPARENT" | "NEG" | "NOT" | "BWNOT" | "TYPEOF" | "CLONE" => (vec![a1], vec![a0]),
        "GETK" => (vec![a2], vec![a0]),
        "DMOVE" => (vec![a1, a3], vec![a0, a2]),
        "PREPCALL" => (vec![a1, a2], vec![a0, a3]),
        "PREPCALLK" => (vec![a2], vec![a0, a3]),
        "GET" | "DELETE" | "EXISTS" | "INSTANCEOF" | "DELEGATE" | "ARITH" | "BITW" | "CMP" => (vec![a1, a2], vec![a0]),
        "CALL" | "TAILCALL" => (std::iter::once(a1).chain(a2..a2 + a3).collect(), vec![a0]),
        "SET" | "NEWSLOT" => (vec![a1, a2, a3], vec![a0]),
        "NEWSLOTA" => (vec![a1, a2, a3], vec![]),
        "EQ" | "NE" => (if a3 != 0 { vec![a2] } else { vec![a2, a1] }, vec![a0]),
        "RETURN" => (if a0 != NOREG { vec![a1] } else { vec![] }, vec![]),
        "LOADNULLS" => (vec![], (a0..a0 + a1).collect()),
        "JZ" | "JNZ" => (vec![a0], vec![]),
        "JMP" => (vec![], vec![]),
        "AND" | "OR" => (vec![a2], vec![a0]),
        "APPENDARRAY" => (if a3 != 0 { vec![a0] } else { vec![a0, a1] }, vec![]),
        "COMPARITHL" => (vec![a1, a2], vec![a0, a1]),
        "INCL" | "PINCL" => (vec![a1], vec![a0, a1]),
        "INC" | "PINC" => (vec![a1, a2], vec![a0]),
        "COMPARITH" => (vec![a1 >> 16, a1 & 0xFFFF, a2], vec![a0]),
        _ => return None,
    })
}

struct Ops {
    jmp: u8,
    jz: u8,
    jnz: u8,
    and: u8,
    or: u8,
    ret: u8,
    eq: u8,
    load: u8,
    prepcallk: u8,
    getk: u8,
    closure: u8,
}
fn ops() -> Ops {
    Ops { jmp: op("JMP"), jz: op("JZ"), jnz: op("JNZ"), and: op("AND"), or: op("OR"), ret: op("RETURN"), eq: op("EQ"), load: op("LOAD"), prepcallk: op("PREPCALLK"), getk: op("GETK"), closure: op("CLOSURE") }
}

pub struct FuncDecomp<'a> {
    f: &'a Func,
    o: Ops,
    ins: &'a [Insn],
    n: usize,
    locals: Vec<(String, i64, i64, i64)>,
    children: RefCell<HashMap<usize, Rc<FuncDecomp<'a>>>>,
    seq: u64,
    declared: HashSet<usize>,
    starts: HashMap<i64, Vec<usize>>,
    target: HashMap<usize, i64>,
    incoming: HashMap<i64, Vec<usize>>,
    loop_back: HashMap<i64, usize>,
    stmts: Vec<Stmt>,
}

fn obj_str(o: &Obj) -> String {
    match &o.val {
        Val::Str(s) => s.clone(),
        v => Obj { ty: o.ty, val: v.clone() }.value_str(),
    }
}

impl<'a> FuncDecomp<'a> {
    fn new(f: &'a Func) -> FuncDecomp<'a> {
        let o = ops();
        let locals: Vec<(String, i64, i64, i64)> = f.localvarinfos.iter().map(|(n, p, a, b)| (obj_str(n), *p as i64, *a as i64, *b as i64)).collect();
        let nparams = f.parameters.len() as i64;
        let declared: HashSet<usize> = locals.iter().enumerate().filter(|(_, l)| l.1 < nparams && l.2 == 0).map(|(k, _)| k).collect();
        let mut starts: HashMap<i64, Vec<usize>> = HashMap::new();
        for (k, l) in locals.iter().enumerate() {
            if !declared.contains(&k) {
                starts.entry(l.2).or_default().push(k);
            }
        }
        let (mut target, mut incoming, mut loop_back) = (HashMap::new(), HashMap::<i64, Vec<usize>>::new(), HashMap::<i64, usize>::new());
        for (pc, i) in f.instructions.iter().enumerate() {
            if [o.jmp, o.jz, o.jnz, o.and, o.or].contains(&i.op) {
                let t = pc as i64 + 1 + i.arg1 as i64;
                target.insert(pc, t);
                incoming.entry(t).or_default().push(pc);
                if i.op == o.jmp && t <= pc as i64 {
                    let e = loop_back.entry(t).or_insert(pc);
                    *e = (*e).max(pc);
                }
            }
        }
        FuncDecomp {
            f,
            o,
            ins: &f.instructions,
            n: f.instructions.len(),
            locals,
            children: RefCell::new(HashMap::new()),
            seq: 0,
            declared,
            starts,
            target,
            incoming,
            loop_back,
            stmts: vec![],
        }
    }

    fn opname(&self, pc: usize) -> &'static str {
        OPS.get(self.ins[pc].op as usize).copied().unwrap_or("?")
    }
    fn tgt(&self, pc: usize) -> i64 {
        self.target[&pc]
    }

    // ---- naming
    fn local_at(&self, r: i64, pc: i64) -> Option<usize> {
        let mut best: Option<usize> = None;
        for (k, (_, p, a, b)) in self.locals.iter().enumerate() {
            if *p == r && *a <= pc && pc <= *b && best.is_none_or(|bk| *a > self.locals[bk].2) {
                best = Some(k);
            }
        }
        best
    }
    fn live_names(&self, pc: i64) -> HashSet<&str> {
        self.locals.iter().filter(|(n, _, a, b)| *a <= pc && pc <= *b && n != "this").map(|(n, ..)| n.as_str()).collect()
    }
    fn not_live(&self, key: &X, pc: i64) -> bool {
        match &key.k {
            K::Const { value: CV::Str(s), .. } => !self.live_names(pc).contains(s.as_str()),
            _ => true,
        }
    }
    fn closure_name(&self, idx: usize) -> Option<String> {
        let n = &self.f.functions[idx].name;
        if n.ty == OT_STRING { Some(obj_str(n)) } else { None }
    }
    fn child(&self, idx: usize) -> Rc<FuncDecomp<'a>> {
        if let Some(c) = self.children.borrow().get(&idx) {
            return c.clone();
        }
        let mut c = FuncDecomp::new(&self.f.functions[idx]);
        c.decompile();
        let c = Rc::new(c);
        self.children.borrow_mut().insert(idx, c.clone());
        c
    }

    // ---- registers
    fn new_e(&mut self, e: X) -> X {
        self.seq += 1;
        e.seq.set(self.seq);
        e
    }
    fn read(&self, st: &mut State, r: i64, pc: i64, consume: bool) -> X {
        if let Some(k) = self.local_at(r, pc) {
            return name(&self.locals[k].0);
        }
        match st.get(r) {
            None => reg(r, false),
            Some(e) => {
                if consume && !e.is_reg() {
                    st.pop(r);
                }
                e
            }
        }
    }

    fn live_after(&self, r: i64, pc: i64, inclusive: bool) -> bool {
        let mut limit: i64 = 4000;
        let mut stack = vec![(pc, !inclusive)];
        let mut seen: HashSet<i64> = HashSet::new();
        while let Some((mut k, mut first)) = stack.pop() {
            if limit <= 0 {
                break;
            }
            while 0 <= k && (k as usize) < self.n && limit > 0 {
                limit -= 1;
                if !first {
                    if seen.contains(&k) {
                        break;
                    }
                    seen.insert(k);
                }
                let i = &self.ins[k as usize];
                let Some((rd, wr)) = insn_regs(i) else { return true };
                if !first && rd.contains(&r) {
                    return true;
                }
                if wr.contains(&r) && i.op != self.o.and && i.op != self.o.or {
                    break;
                }
                first = false;
                if i.op == self.o.ret {
                    break;
                }
                if let Some(&t) = self.target.get(&(k as usize)) {
                    if i.op == self.o.jmp {
                        k = t;
                        continue;
                    }
                    if !((i.op == self.o.and || i.op == self.o.or) && i.arg0 as i64 == r) {
                        stack.push((t, false));
                    }
                }
                k += 1;
            }
        }
        limit <= 0
    }

    fn write(&mut self, st: &mut State, r: i64, e: X, pc: i64, out: &mut Vec<Stmt>) {
        if let Some(k) = self.local_at(r, pc)
            && (self.declared.contains(&k) || self.locals[k].2 <= pc) {
                let n = name(&self.locals[k].0);
                self.emit(st, out, pc, Stmt::Assign(n, "=".into(), e));
                return;
            }
        if let Some(old) = st.get(r)
            && old.se() {
                self.flush(st, out, pc, Some(old.seq.get()), false, false);
            }
        st.set(r, e);
    }

    fn flush(&mut self, st: &mut State, out: &mut Vec<Stmt>, pc: i64, upto: Option<u64>, pure: bool, inclusive: bool) {
        let mut items = st.regs.clone();
        items.sort_by_key(|(_, e)| e.seq.get());
        for (r, e) in items {
            if e.simple() && !e.is_reg() {
                continue;
            }
            if e.is_reg() {
                continue;
            }
            if upto.is_some_and(|u| e.seq.get() > u) {
                continue;
            }
            if e.se() {
                if self.live_after(r, pc, inclusive) {
                    out.push(Stmt::Assign(reg(r, true), "=".into(), e));
                    st.set(r, reg(r, true));
                } else {
                    out.push(Stmt::Expr(e));
                    st.pop(r);
                }
            } else if pure && !matches!(e.k, K::ThisArg { .. }) {
                if self.live_after(r, pc, inclusive) {
                    out.push(Stmt::Assign(reg(r, true), "=".into(), e));
                    st.set(r, reg(r, true));
                } else {
                    st.pop(r);
                }
            }
        }
    }

    fn emit(&mut self, st: &mut State, out: &mut Vec<Stmt>, pc: i64, s: Stmt) {
        self.flush(st, out, pc, None, true, false);
        out.push(s);
    }

    fn declare(&mut self, st: &mut State, pc: i64, out: &mut Vec<Stmt>, block_end: bool) {
        let ks = self.starts.get(&pc).cloned().unwrap_or_default();
        for k in ks {
            if self.declared.contains(&k) {
                continue;
            }
            let (nm, slot, start, stop) = self.locals[k].clone();
            if (start > stop) != block_end {
                continue;
            }
            self.declared.insert(k);
            let e = st.pop(slot);
            if e.is_none() && start > stop {
                continue;
            }
            let Some(e) = e else {
                out.push(Stmt::Comment(format!("local {nm} (slot {slot}) starts here; its initial value was set in bytecode above")));
                continue;
            };
            let val = match &e.k {
                K::Const { kind: Some(OT_NULL), text, .. } if text == "null" => None,
                _ => Some(e),
            };
            self.emit(st, out, pc, Stmt::Local(nm, val));
        }
    }

    // ---- structuring
    fn decompile(&mut self) {
        let mut out = vec![];
        let mut st = State::default();
        let r = self.block(0, self.n as i64, &mut st, &mut out, None, None, None, true).map(|_| ());
        let out = match r {
            Ok(()) => {
                self.flush(&mut st, &mut out, self.n as i64 - 1, None, false, false);
                out
            }
            Err(Unstructured(m)) => vec![Stmt::Asm(0, self.n, if m.is_empty() { "unstructured".into() } else { m })],
        };
        self.stmts = self.prettify(out);
    }

    #[allow(clippy::too_many_arguments)]
    fn block(&mut self, start: i64, end: i64, st: &mut State, out: &mut Vec<Stmt>, brk: Option<i64>, cont: Option<i64>, skip_head: Option<i64>, top: bool) -> R<i64> {
        let mut pc = start;
        while pc < end {
            self.declare(st, pc, out, false);
            if let Some(&back) = self.loop_back.get(&pc)
                && Some(pc) != skip_head && (back as i64) < end {
                    pc = self.guard(Handler::Loop, pc, Some(back as i64 + 1), st, out, brk, cont, None)?;
                    continue;
                }
            let p = pc as usize;
            let i = self.ins[p].clone();
            let nm = self.opname(p);
            if nm == "JZ" || nm == "JNZ" {
                pc = self.guard(Handler::If, pc, None, st, out, brk, cont, Some(end))?;
            } else if nm == "AND" || nm == "OR" {
                let t = self.tgt(p);
                pc = self.guard(Handler::AndOr, pc, Some(t), st, out, brk, cont, Some(end))?;
            } else if nm == "JMP" {
                let t = self.tgt(p);
                if t == pc + 1 {
                    pc += 1;
                } else if Some(t) == brk {
                    self.flush(st, out, pc, None, true, false);
                    out.push(Stmt::Break);
                    pc += 1;
                } else if Some(t) == cont {
                    self.flush(st, out, pc, None, true, false);
                    out.push(Stmt::Continue);
                    pc += 1;
                } else if pc < t && t <= end && ((pc + 1)..t).all(|x| self.incoming.get(&x).is_none_or(|v| v.iter().all(|&s| pc < s as i64 && (s as i64) < t))) {
                    pc = t;
                } else {
                    pc = self.fallback(pc, pc + 1, st, out, brk, cont, end, "unmatched jump")?;
                }
            } else if (nm == "EQ" || nm == "NE") && self.is_switch(p) {
                pc = self.guard(Handler::Switch, pc, None, st, out, brk, cont, Some(end))?;
            } else if nm == "RETURN" {
                if top && p == self.n - 1 && i.arg0 as i64 == NOREG {
                    pc += 1;
                    continue;
                }
                let val = if i.arg0 as i64 != NOREG { Some(self.read(st, i.arg1 as i64, pc, true)) } else { None };
                self.emit(st, out, pc, Stmt::Return(val));
                pc += 1;
            } else {
                match self.simple(&i, pc, st, out) {
                    Ok(()) => pc += 1,
                    Err(Unstructured(m)) => pc = self.fallback(pc, pc + 1, st, out, brk, cont, end, &m)?,
                }
            }
        }
        self.declare(st, pc, out, true);
        Ok(pc)
    }

    #[allow(clippy::too_many_arguments)]
    fn guard(&mut self, h: Handler, pc: i64, hi: Option<i64>, st: &mut State, out: &mut Vec<Stmt>, brk: Option<i64>, cont: Option<i64>, end: Option<i64>) -> R<i64> {
        let (saved_regs, saved_decl, saved_len) = (st.clone(), self.declared.clone(), out.len());
        let r = match h {
            Handler::Loop => self.do_loop(pc, st, out),
            Handler::If => self.do_if(pc, st, out, brk, cont, end.unwrap()),
            Handler::AndOr => self.do_andor(pc, st, out, brk, cont, end.unwrap()),
            Handler::Switch => self.do_switch(pc, st, out, cont, end.unwrap()),
        };
        match r {
            Ok(v) => Ok(v),
            Err(Unstructured(m)) => {
                *st = saved_regs;
                self.declared = saved_decl;
                out.truncate(saved_len);
                let hi = hi.unwrap_or(pc + 1);
                self.fallback(pc, hi, st, out, brk, cont, end.unwrap_or(self.n as i64), &m)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fallback(&mut self, lo: i64, hi: i64, st: &mut State, out: &mut Vec<Stmt>, brk: Option<i64>, cont: Option<i64>, end: i64, reason: &str) -> R<i64> {
        let mut hi = hi.max(lo + 1);
        let exits = [brk, cont, Some(end)];
        let mut changed = true;
        while changed {
            changed = false;
            for k in lo..hi {
                let Some(&t) = self.target.get(&(k as usize)) else { continue };
                if exits.contains(&Some(t)) || (lo <= t && t <= hi) {
                    continue;
                }
                if t < lo || t > end {
                    return fail(format!("{reason}; jump at {k} leaves region"));
                }
                hi = t;
                changed = true;
            }
            for t in (lo + 1)..hi {
                for &s in self.incoming.get(&t).cloned().unwrap_or_default().iter() {
                    let s = s as i64;
                    if !(lo <= s && s < hi) {
                        if s < lo || s >= end {
                            return fail(format!("{reason}; jump into region at {t}"));
                        }
                        hi = s + 1;
                        changed = true;
                    }
                }
            }
        }
        hi = hi.min(end);
        let mut regs_read: HashSet<i64> = HashSet::new();
        for k in lo..hi {
            match insn_regs(&self.ins[k as usize]) {
                Some((rd, _)) => regs_read.extend(rd),
                None => regs_read.extend(0..256),
            }
        }
        self.flush(st, out, lo, None, true, false);
        let mut items = st.regs.clone();
        items.sort_by_key(|(_, e)| e.seq.get());
        for (r, e) in items {
            if regs_read.contains(&r) && !e.is_reg() {
                out.push(Stmt::Assign(reg(r, true), "=".into(), e));
            }
        }
        out.push(Stmt::Asm(lo as usize, hi as usize, reason.to_string()));
        st.regs.clear();
        for (k, l) in self.locals.iter().enumerate() {
            if lo < l.2 && l.2 <= hi {
                self.declared.insert(k);
            }
        }
        Ok(hi)
    }

    fn sub(&mut self, lo: i64, hi: i64, st: &mut State, brk: Option<i64>, cont: Option<i64>, skip_head: Option<i64>) -> R<Vec<Stmt>> {
        let mut out = vec![];
        let pc = self.block(lo, hi, st, &mut out, brk, cont, skip_head, false)?;
        if pc != hi {
            return fail("region overran");
        }
        Ok(out)
    }

    fn do_if(&mut self, pc: i64, st: &mut State, out: &mut Vec<Stmt>, brk: Option<i64>, cont: Option<i64>, end: i64) -> R<i64> {
        let p = pc as usize;
        let i = self.ins[p].clone();
        let t = self.tgt(p);
        let mut cond = self.read(st, i.arg0 as i64, pc, true);
        if i.op == self.o.jnz {
            cond = unary("!", cond, false);
        }
        self.flush(st, out, pc, None, false, false);
        if Some(t) == brk || Some(t) == cont {
            let s = if Some(t) == brk { Stmt::Break } else { Stmt::Continue };
            out.push(Stmt::If(unary("!", cond, false), vec![s], vec![]));
            return Ok(pc + 1);
        }
        if !(pc < t && t <= end) {
            return fail("conditional jump leaves region");
        }
        let (else_lo, mut else_hi, mut then_hi) = (t, t, t);
        let j = t - 1;
        if j > pc && self.ins[j as usize].op == self.o.jmp {
            let e = self.tgt(j as usize);
            if t < e && e <= end {
                then_hi = j;
                else_hi = e;
            }
        }
        let (mut st1, mut st2) = (st.clone(), st.clone());
        let mut then = self.sub(pc + 1, then_hi, &mut st1, brk, cont, None)?;
        let mut els = if else_hi > else_lo { self.sub(else_lo, else_hi, &mut st2, brk, cont, None)? } else { vec![] };
        let same = |a: Option<X>, b: Option<X>| match (a, b) {
            (Some(a), Some(b)) => Rc::ptr_eq(&a, &b),
            (None, None) => true,
            _ => false,
        };
        let union = PySet::union(&PySet::from_keys(&st1.keys()), &PySet::from_keys(&st2.keys()));
        let mut diff_set = PySet::new();
        for r in union.iter() {
            if !same(st1.get(r), st2.get(r)) {
                diff_set.add(r);
            }
        }
        let diff = diff_set.iter();
        if then.is_empty() && els.is_empty() && diff.len() == 1 {
            let r = diff[0];
            let (a, b) = (st1.get(r), st2.get(r));
            if let (Some(a), Some(b)) = (a, b)
                && else_hi > else_lo && self.local_at(r, pc).is_none() && self.live_after(r, else_hi, true) {
                    st.regs = st1.regs.iter().filter(|(k, _)| !diff.contains(k)).cloned().collect();
                    let se = cond.se() || a.se() || b.se();
                    let tern = self.new_e(mk(K::Tern { c: cond, a, b, se }));
                    st.set(r, tern);
                    return Ok(else_hi);
                }
        }
        self.flush(&mut st1, &mut then, then_hi, None, false, true);
        self.flush(&mut st2, &mut els, else_hi, None, false, true);
        let mut merged: Vec<(i64, X)> = vec![];
        for &r in &diff {
            if self.local_at(r, pc).is_none() && self.live_after(r, else_hi, true) {
                for (s, body) in [(&st1, &mut then), (&st2, &mut els)] {
                    if let Some(e) = s.get(r)
                        && !e.is_reg() {
                            body.push(Stmt::Assign(reg(r, true), "=".into(), e));
                        }
                }
                merged.push((r, reg(r, true)));
            }
        }
        st.regs = st1.regs.iter().filter(|(k, v)| !diff.contains(k) && st2.get(*k).is_some_and(|w| Rc::ptr_eq(&w, v))).cloned().collect();
        for (r, e) in merged {
            st.set(r, e);
        }
        out.push(Stmt::If(cond, then, els));
        Ok(else_hi)
    }

    fn do_andor(&mut self, pc: i64, st: &mut State, _out: &mut Vec<Stmt>, brk: Option<i64>, cont: Option<i64>, end: i64) -> R<i64> {
        let p = pc as usize;
        let i = self.ins[p].clone();
        let t = self.tgt(p);
        if !(pc < t && t <= end) {
            return fail("&&/|| jump leaves region");
        }
        let first = self.read(st, i.arg2 as i64, pc, false);
        let mut st1 = st.clone();
        st1.pop(i.arg2 as i64);
        st1.pop(i.arg0 as i64);
        let stmts = self.sub(pc + 1, t, &mut st1, brk, cont, None)?;
        let second = st1.get(i.arg0 as i64);
        if !stmts.is_empty() || second.is_none() || self.local_at(i.arg0 as i64, pc).is_some() {
            return fail("&&/|| operand is not a pure expression");
        }
        let keep: Vec<(i64, X)> = st1.regs.iter().filter(|(k, v)| st.get(*k).is_some_and(|w| Rc::ptr_eq(&w, v)) && *k != i.arg0 as i64).cloned().collect();
        st.regs = keep;
        let e = self.new_e(bin(if i.op == self.o.and { "&&" } else { "||" }, first, second.unwrap(), false));
        st.set(i.arg0 as i64, e);
        Ok(t)
    }

    fn do_loop(&mut self, h: i64, st: &mut State, out: &mut Vec<Stmt>) -> R<i64> {
        let j = self.loop_back[&h] as i64;
        let x = j + 1;
        self.flush(st, out, h, None, true, false);
        let (mut cond, mut body_lo) = (None, h);
        let mut k = h;
        while k < j {
            let op = self.ins[k as usize].op;
            if op == self.o.jz || op == self.o.jnz {
                if self.tgt(k as usize) == x {
                    let mut st1 = State::default();
                    let pre_empty = matches!(self.sub(h, k, &mut st1, None, None, Some(h)), Ok(v) if v.is_empty());
                    if pre_empty {
                        let mut c = self.read(&mut st1, self.ins[k as usize].arg0 as i64, k, true);
                        if op == self.o.jnz {
                            c = unary("!", c, false);
                        }
                        cond = Some(c);
                        body_lo = k + 1;
                    }
                }
                break;
            }
            if op == self.o.jmp || op == self.o.ret || ((op == self.o.and || op == self.o.or) && self.tgt(k as usize) > j) {
                break;
            }
            if op == self.o.and || op == self.o.or {
                k = self.tgt(k as usize);
                continue;
            }
            k += 1;
        }
        let mut incr_lo: Option<i64> = None;
        for s in body_lo..j {
            let Some(&t) = self.target.get(&(s as usize)) else { continue };
            if self.ins[s as usize].op != self.o.jmp || !(s < t && t < j) {
                continue;
            }
            if self.incoming.get(&(s + 1)).is_some_and(|v| v.iter().any(|&q| self.ins[q].op == self.o.jz || self.ins[q].op == self.o.jnz)) {
                continue;
            }
            let tail_plain = (t..j).all(|q| !self.target.contains_key(&(q as usize)) && self.ins[q as usize].op != self.o.ret);
            if tail_plain && incr_lo.is_none_or(|lo| t > lo) {
                incr_lo = Some(t);
            }
        }
        st.regs.clear();
        if let Some(il) = incr_lo {
            let body = self.sub(body_lo, il, &mut State::default(), Some(x), Some(il), Some(h))?;
            let mut st2 = State::default();
            let mut incr = self.sub(il, j, &mut st2, None, None, None)?;
            self.flush(&mut st2, &mut incr, j, None, false, true);
            if incr.len() != 1 || !matches!(incr[0], Stmt::Expr(_) | Stmt::Assign(..)) {
                return fail("for-loop increment is not a single expression");
            }
            out.push(Stmt::For(None, cond, Box::new(incr.remove(0)), body));
        } else {
            let mut st3 = State::default();
            let mut body = self.sub(body_lo, j, &mut st3, Some(x), Some(h), Some(h))?;
            self.flush(&mut st3, &mut body, j, None, false, true);
            out.push(Stmt::While(cond.unwrap_or_else(|| konst("true", CV::None, None)), body));
        }
        st.regs.clear();
        Ok(x)
    }

    fn is_switch(&self, pc: usize) -> bool {
        let i = &self.ins[pc];
        if i.op != self.o.eq || i.arg3 != 0 || i.arg0 as i32 != i.arg1 || i.arg2 == i.arg0 {
            return false;
        }
        if pc + 1 >= self.n || self.ins[pc + 1].op != self.o.jz || self.ins[pc + 1].arg0 != i.arg0 {
            return false;
        }
        self.local_at(i.arg2 as i64, pc as i64).is_none() && i.arg2 < i.arg0
    }

    fn do_switch(&mut self, pc: i64, st: &mut State, out: &mut Vec<Stmt>, cont: Option<i64>, end: i64) -> R<i64> {
        let x = self.ins[pc as usize].arg2 as i64;
        let Some(subj) = st.pop(x) else { return fail("switch subject unknown") };
        let trg = self.ins[pc as usize].arg0 as i64;
        let first_val = self.read(st, trg, pc, true);
        self.flush(st, out, pc, None, false, false);
        let mut cases: Vec<(X, i64, i64)> = vec![];
        let (mut eq, mut val) = (pc, first_val);
        let last_next;
        loop {
            let jz = eq + 1;
            let nxt = self.tgt(jz as usize);
            if !(jz < nxt && nxt <= end) {
                return fail("switch case jump leaves region");
            }
            let mut nexteq = None;
            if self.ins[(nxt - 1) as usize].op == self.o.jmp && nxt - 1 > jz {
                let mut k = nxt;
                while k < end && !self.target.contains_key(&(k as usize)) && self.ins[k as usize].op != self.o.ret {
                    let ins = &self.ins[k as usize];
                    if ins.op == self.o.eq
                        && ins.arg0 as i32 == ins.arg1
                        && ins.arg2 as i64 == x
                        && k + 1 < end
                        && self.ins[(k + 1) as usize].op == self.o.jz
                        && self.tgt((nxt - 1) as usize) == k + 2
                    {
                        nexteq = Some(k);
                        break;
                    }
                    k += 1;
                }
            }
            cases.push((val.clone(), jz + 1, if nexteq.is_some() { nxt - 1 } else { nxt }));
            let Some(ne) = nexteq else {
                last_next = nxt;
                break;
            };
            let mut st1 = State::default();
            let pre = self.sub(nxt, ne, &mut st1, None, None, None)?;
            let a0 = self.ins[ne as usize].arg0 as i64;
            if !pre.is_empty() || !st1.contains(a0) {
                return fail("switch case value is not a pure expression");
            }
            val = st1.get(a0).unwrap();
            eq = ne;
        }
        let mut sw_end = last_next;
        for k in pc..last_next {
            if let Some(&t) = self.target.get(&(k as usize))
                && self.ins[k as usize].op == self.o.jmp && last_next < t && t <= end {
                    sw_end = sw_end.max(t);
                }
        }
        let mut arms = vec![];
        for (v, lo, hi) in cases {
            arms.push((Some(v), self.case_body(lo, hi, sw_end, cont)?));
        }
        if sw_end > last_next {
            arms.push((None, self.case_body(last_next, sw_end, sw_end, cont)?));
        }
        out.push(Stmt::Switch(subj, arms));
        st.regs.clear();
        Ok(sw_end)
    }

    fn case_body(&mut self, lo: i64, hi: i64, sw_end: i64, cont: Option<i64>) -> R<Vec<Stmt>> {
        let mut st = State::default();
        let mut body = self.sub(lo, hi, &mut st, Some(sw_end), cont, None)?;
        self.flush(&mut st, &mut body, hi, None, false, true);
        Ok(body)
    }

    fn lit(&self, k: i64) -> X {
        if k >= 0 && (k as usize) < self.f.literals.len() {
            const_of(&self.f.literals[k as usize])
        } else {
            konst(format!("$lit{k}"), CV::None, None)
        }
    }

    fn put(&mut self, st: &mut State, r: i64, e: X, pc: i64, out: &mut Vec<Stmt>) {
        let e = self.new_e(e);
        self.write(st, r, e, pc, out);
    }

    fn simple(&mut self, i: &Insn, pc: i64, st: &mut State, out: &mut Vec<Stmt>) -> R<()> {
        let nm = OPS.get(i.op as usize).copied().unwrap_or("?");
        let (a0, a1, a2, a3) = (i.arg0 as i64, i.arg1 as i64, i.arg2 as i64, i.arg3 as i64);
        match nm {
            "LOAD" => {
                let l = self.lit(a1);
                self.put(st, a0, l, pc, out);
            }
            "LOADINT" => self.put(st, a0, konst(a1.to_string(), CV::Int(a1), Some(OT_INTEGER)), pc, out),
            "LOADFLOAT" => self.put(st, a0, konst(fmt_float(f32::from_bits(i.arg1 as u32) as f64), CV::None, None), pc, out),
            "LOADBOOL" => self.put(st, a0, konst(if a1 != 0 { "true" } else { "false" }, CV::None, None), pc, out),
            "DLOAD" => {
                let l = self.lit(a1);
                self.put(st, a0, l, pc, out);
                let l = self.lit(a3);
                self.put(st, a2, l, pc, out);
            }
            "LOADNULLS" => {
                for r in a0..a0 + a1 {
                    self.put(st, r, konst("null", CV::None, Some(OT_NULL)), pc, out);
                }
            }
            "LOADROOTTABLE" => self.put(st, a0, mk(K::Root), pc, out),
            "MOVE" => {
                let v = self.read(st, a1, pc, true);
                self.put(st, a0, v, pc, out);
            }
            "DMOVE" => {
                let v1 = self.read(st, a1, pc, true);
                let v3 = self.read(st, a3, pc, true);
                self.put(st, a0, v1, pc, out);
                self.put(st, a2, v3, pc, out);
            }
            "GETK" => {
                let obj = self.read(st, a2, pc, true);
                let key = self.lit(a1);
                let bare = self.not_live(&self.lit(a1), pc);
                self.put(st, a0, mk(K::Member { obj, key, bare_ok: bare }), pc, out);
            }
            "GET" => {
                let key = self.read(st, a2, pc, true);
                let obj = self.read(st, a1, pc, true);
                self.put(st, a0, mk(K::Member { obj, key, bare_ok: false }), pc, out);
            }
            "PREPCALLK" | "PREPCALL" => {
                let key = if nm == "PREPCALLK" { self.lit(a1) } else { self.read(st, a1, pc, true) };
                let obj = self.read(st, a2, pc, true);
                let bare = matches!(key.k, K::Const { .. }) && self.not_live(&key, pc);
                let prec = obj.prec();
                let this = self.new_e(mk(K::ThisArg { obj: obj.clone(), prec }));
                self.put(st, a0, mk(K::Member { obj, key, bare_ok: bare }), pc, out);
                self.put(st, a3, this, pc, out);
            }
            "CALL" | "TAILCALL" => {
                let f = self.read(st, a1, pc, true);
                let this = if a3 > 0 { self.read(st, a2, pc, true) } else { konst("null", CV::None, None) };
                let args: Vec<X> = ((a2 + 1)..(a2 + a3)).map(|r| self.read(st, r, pc, true)).collect();
                let e = self.new_e(mk(K::Call { f, this, args }));
                if a0 == NOREG {
                    self.emit(st, out, pc, Stmt::Expr(e));
                } else {
                    self.write(st, a0, e, pc, out);
                }
            }
            "SET" | "NEWSLOT" => {
                let val = self.read(st, a3, pc, true);
                let key = self.read(st, a2, pc, true);
                let obj = self.read(st, a1, pc, true);
                let bare = matches!(key.k, K::Const { .. }) && self.not_live(&key, pc);
                let lhs = mk(K::Member { obj: obj.clone(), key: key.clone(), bare_ok: bare });
                let funcdecl = match (&val.k, &obj.k, &key.k) {
                    (K::Closure(idx), K::Name(o), K::Const { value, .. }) if nm == "NEWSLOT" && o == "this" => {
                        let cn = self.closure_name(*idx);
                        let eq = match (value, &cn) {
                            (CV::Str(s), Some(c)) => s == c,
                            (CV::None, None) => true,
                            _ => false,
                        };
                        if eq && value.as_str().is_some_and(is_ident) { Some(*idx) } else { None }
                    }
                    _ => None,
                };
                match funcdecl {
                    Some(idx) => self.emit(st, out, pc, Stmt::FuncDecl(idx)),
                    None => self.emit(st, out, pc, Stmt::Assign(lhs.clone(), (if nm == "SET" { "=" } else { "<-" }).into(), val)),
                }
                if a0 != a3 {
                    let e = self.new_e(lhs);
                    self.write(st, a0, e, pc, out);
                }
            }
            "NEWSLOTA" => {
                let tbl = st.get(a1);
                match tbl {
                    Some(t) if matches!(t.k, K::Table(_)) && self.local_at(a1, pc).is_none() && a0 & 2 == 0 => {
                        let val = self.read(st, a3, pc, true);
                        let key = self.read(st, a2, pc, true);
                        if let K::Table(items) = &t.k {
                            items.borrow_mut().push((key, val));
                        }
                    }
                    _ => return fail("NEWSLOTA on a non-literal"),
                }
            }
            "NEWTABLE" => self.put(st, a0, mk(K::Table(RefCell::new(vec![]))), pc, out),
            "NEWARRAY" => self.put(st, a0, mk(K::Array(RefCell::new(vec![]))), pc, out),
            "APPENDARRAY" => {
                let arr = st.get(a0);
                let Some(arr) = arr.filter(|a| matches!(a.k, K::Array(_))) else { return fail("APPENDARRAY on a non-literal") };
                let v = if a3 != 0 { self.lit(a1) } else { self.read(st, a1, pc, true) };
                if let K::Array(items) = &arr.k {
                    items.borrow_mut().push(v);
                }
            }
            "EQ" | "NE" => {
                let b = if a3 != 0 { self.lit(a1) } else { self.read(st, a1, pc, true) };
                let a = self.read(st, a2, pc, true);
                self.put(st, a0, bin(if nm == "EQ" { "==" } else { "!=" }, a, b, false), pc, out);
            }
            "ARITH" => {
                let b = self.read(st, a1, pc, true);
                let a = self.read(st, a2, pc, true);
                let op = char::from_u32(a3 as u32).unwrap_or('?').to_string();
                self.put(st, a0, bin(&op, a, b, false), pc, out);
            }
            "BITW" | "CMP" => {
                let ops: &[(i64, &str)] = if nm == "BITW" {
                    &[(0, "&"), (2, "|"), (3, "^"), (4, "<<"), (5, ">>"), (6, ">>>")]
                } else {
                    &[(0, ">"), (2, ">="), (3, "<"), (4, "<=")]
                };
                let Some((_, o)) = ops.iter().find(|(k, _)| *k == a3) else {
                    return fail(if nm == "BITW" { "unknown bitwise op" } else { "unknown compare op" });
                };
                let b = self.read(st, a1, pc, true);
                let a = self.read(st, a2, pc, true);
                self.put(st, a0, bin(o, a, b, false), pc, out);
            }
            "NEG" | "NOT" | "BWNOT" | "TYPEOF" | "CLONE" => {
                let o = match nm {
                    "NEG" => "-",
                    "NOT" => "!",
                    "BWNOT" => "~",
                    "TYPEOF" => "typeof",
                    _ => "clone",
                };
                let v = self.read(st, a1, pc, true);
                let e = match &v.k {
                    K::Const { text, value: CV::Int(n), kind: Some(OT_INTEGER) } if nm == "NEG" => {
                        let t = if !text.starts_with('-') { format!("-{text}") } else { format!("-({text})") };
                        konst(t, CV::Int(-n), Some(OT_INTEGER))
                    }
                    _ => unary(o, v, false),
                };
                self.put(st, a0, e, pc, out);
            }
            "VARGC" => self.put(st, a0, mk(K::Vargc), pc, out),
            "GETVARGV" => {
                let v = self.read(st, a1, pc, true);
                self.put(st, a0, mk(K::Vargv(v)), pc, out);
            }
            "CLOSURE" => {
                if !(a1 >= 0 && (a1 as usize) < self.f.functions.len()) {
                    return fail("bad closure index");
                }
                self.put(st, a0, mk(K::Closure(a1 as usize)), pc, out);
            }
            "DELEGATE" => {
                let tbl = self.read(st, a1, pc, true);
                let parent = self.read(st, a2, pc, true);
                self.put(st, a0, mk(K::Delegate { parent, table: tbl }), pc, out);
            }
            "EXISTS" => {
                let obj = self.read(st, a1, pc, true);
                let key = self.read(st, a2, pc, true);
                self.put(st, a0, bin("in", key, obj, false), pc, out);
            }
            "INSTANCEOF" => {
                let a = self.read(st, a1, pc, true);
                let b = self.read(st, a2, pc, true);
                self.put(st, a0, bin("instanceof", a, b, false), pc, out);
            }
            "DELETE" => {
                let obj = self.read(st, a1, pc, true);
                let key = self.read(st, a2, pc, true);
                self.put(st, a0, unary("delete", mk(K::Member { obj, key, bare_ok: false }), true), pc, out);
            }
            "INCL" | "PINCL" => {
                let Some(k) = self.local_at(a1, pc) else { return fail("increment of a non-local") };
                let delta = (a3 & 0xFF) as u8 as i8 as i64;
                let var = name(&self.locals[k].0);
                let e = if delta == 1 || delta == -1 {
                    let o = if delta == 1 { "++" } else { "--" };
                    if nm == "INCL" { unary(o, var, true) } else { mk(K::Postfix { op: o.into(), e: var }) }
                } else if nm == "INCL" {
                    bin("+=", var, konst(delta.to_string(), CV::None, None), true)
                } else {
                    return fail("post-increment by a step other than 1");
                };
                let e = self.new_e(e);
                self.write(st, a0, e, pc, out);
            }
            "COMPARITHL" => {
                let Some(k) = self.local_at(a1, pc) else { return fail("compound assignment to a non-local") };
                let val = self.read(st, a2, pc, true);
                let op = format!("{}=", char::from_u32(a3 as u32).unwrap_or('?'));
                let n = self.locals[k].0.clone();
                self.emit(st, out, pc, Stmt::Assign(name(&n), op, val));
                let e = self.new_e(name(&n));
                self.write(st, a0, e, pc, out);
            }
            _ => return fail(format!("unsupported opcode {nm}")),
        }
        Ok(())
    }

    // ---- cosmetics
    fn prettify(&self, stmts: Vec<Stmt>) -> Vec<Stmt> {
        let mut res: Vec<Stmt> = vec![];
        for s in stmts {
            let s = self.prettify_inner(s);
            if let Stmt::While(cond, body) = &s
                && let (Some(prev), Some(last)) = (res.last(), body.last()) {
                    let var: Option<&str> = match prev {
                        Stmt::Local(n, _) => Some(n),
                        Stmt::Assign(l, o, _) if o == "=" => if let K::Name(n) = &l.k { Some(n) } else { None },
                        _ => None,
                    };
                    let inc_var: Option<&str> = match last {
                        Stmt::Expr(e) => match &e.k {
                            K::Unary { op, e: v, .. } | K::Postfix { op, e: v } if op == "++" || op == "--" => {
                                if let K::Name(n) = &v.k { Some(n) } else { None }
                            }
                            _ => None,
                        },
                        Stmt::Assign(l, o, _) if o == "+=" || o == "-=" => if let K::Name(n) = &l.k { Some(n) } else { None },
                        _ => None,
                    };
                    if var.is_some_and(|v| !v.is_empty()) && var == inc_var && !has_continue(body) {
                        let prev = res.pop().unwrap();
                        let mut body = body.clone();
                        let last = body.pop().unwrap();
                        res.push(Stmt::For(Some(Box::new(prev)), Some(cond.clone()), Box::new(last), body));
                        continue;
                    }
                }
            res.push(s);
        }
        res
    }

    fn prettify_inner(&self, s: Stmt) -> Stmt {
        match s {
            Stmt::If(c, a, b) => Stmt::If(c, self.prettify(a), self.prettify(b)),
            Stmt::While(c, b) => Stmt::While(c, self.prettify(b)),
            Stmt::For(i, c, inc, b) => Stmt::For(i, c, inc, self.prettify(b)),
            Stmt::Switch(v, arms) => Stmt::Switch(v, arms.into_iter().map(|(v, b)| (v, self.prettify(b))).collect()),
            s => s,
        }
    }

    // ---- rendering
    fn params(&self) -> String {
        let mut ps: Vec<String> = self.f.parameters.iter().skip(1).map(obj_str).collect();
        if self.f.varparams != 0 {
            ps.push("...".into());
        }
        ps.join(", ")
    }

    fn render_closure(&self, idx: usize, ind: &str, nm: Option<&str>) -> String {
        let c = self.child(idx);
        let head = match nm {
            Some(n) => format!("function {n}({})", c.params()),
            None => format!("function ({})", c.params()),
        };
        let body = c.render_block(&c.stmts, &format!("{ind}{IND}"));
        if body.is_empty() { format!("{head} {{}}") } else { format!("{head} {{\n{body}{ind}}}") }
    }

    fn render_block(&self, stmts: &[Stmt], ind: &str) -> String {
        stmts.iter().map(|s| self.render_stmt(s, ind)).collect()
    }

    fn render_stmt(&self, s: &Stmt, ind: &str) -> String {
        let inner = format!("{ind}{IND}");
        match s {
            Stmt::Expr(e) => format!("{ind}{};\n", render(e, self, ind)),
            Stmt::Local(n, None) => format!("{ind}local {n};\n"),
            Stmt::Local(n, Some(e)) => format!("{ind}local {n} = {};\n", render(e, self, ind)),
            Stmt::Assign(l, o, r) => format!("{ind}{} {o} {};\n", render(l, self, ind), render(r, self, ind)),
            Stmt::FuncDecl(idx) => format!("{ind}{}\n", self.render_closure(*idx, ind, self.closure_name(*idx).as_deref())),
            Stmt::Return(None) => format!("{ind}return;\n"),
            Stmt::Return(Some(e)) => format!("{ind}return {};\n", render(e, self, ind)),
            Stmt::Break => format!("{ind}break;\n"),
            Stmt::Continue => format!("{ind}continue;\n"),
            Stmt::Comment(t) => format!("{ind}// {t}\n"),
            Stmt::If(c, then, els) => {
                let mut text = format!("{ind}if ({}) {{\n{}{ind}}}", render(c, self, ind), self.render_block(then, &inner));
                let mut els = els;
                while !els.is_empty() {
                    if let (1, Stmt::If(c2, t2, e2)) = (els.len(), &els[0]) {
                        text += &format!(" else if ({}) {{\n{}{ind}}}", render(c2, self, ind), self.render_block(t2, &inner));
                        els = e2;
                    } else {
                        text += &format!(" else {{\n{}{ind}}}", self.render_block(els, &inner));
                        break;
                    }
                }
                text + "\n"
            }
            Stmt::While(c, b) => format!("{ind}while ({}) {{\n{}{ind}}}\n", render(c, self, ind), self.render_block(b, &inner)),
            Stmt::For(init, cond, incr, body) => {
                let strip = |t: String| t.trim().trim_end_matches(';').to_string();
                let init = init.as_ref().map(|s| strip(self.render_stmt(s, ""))).unwrap_or_default();
                let cond = cond.as_ref().map(|c| render(c, self, ind)).unwrap_or_default();
                let incr = strip(self.render_stmt(incr, ""));
                format!("{ind}for ({init}; {cond}; {incr}) {{\n{}{ind}}}\n", self.render_block(body, &inner))
            }
            Stmt::Switch(v, arms) => {
                let mut text = format!("{ind}switch ({}) {{\n", render(v, self, ind));
                for (val, body) in arms {
                    let label = match val {
                        None => "default:".to_string(),
                        Some(v) => format!("case {}:", render(v, self, ind)),
                    };
                    text += &format!("{ind}{IND}{label}\n{}", self.render_block(body, &format!("{ind}{IND}{IND}")));
                }
                text + &format!("{ind}}}\n")
            }
            Stmt::Asm(lo, hi, reason) => self.render_asm(*lo, *hi, reason, ind),
        }
    }

    fn render_asm(&self, lo: usize, hi: usize, reason: &str, ind: &str) -> String {
        let mut lines = vec![format!("{ind}// ---- ASM FALLBACK pc {lo}..{} ({reason}) ----", hi as i64 - 1)];
        for k in lo..hi {
            let i = &self.ins[k];
            let note = if let Some(t) = self.target.get(&k) {
                format!("  -> pc {t}")
            } else if (i.op == self.o.load || i.op == self.o.prepcallk || i.op == self.o.getk) && i.arg1 >= 0 && (i.arg1 as usize) < self.f.literals.len() {
                format!("  ; {}", fmt_obj(&self.f.literals[i.arg1 as usize]))
            } else if i.op == self.o.closure && i.arg1 >= 0 && (i.arg1 as usize) < self.f.functions.len() {
                format!("  ; closure {}", self.closure_name(i.arg1 as usize).unwrap_or_else(|| "None".into()))
            } else {
                String::new()
            };
            lines.push(format!("{ind}// [{k:4}] {}{note}", i.repr()));
        }
        lines.push(format!("{ind}// ---- END ASM ----"));
        for k in lo..hi {
            let i = &self.ins[k];
            if i.op == self.o.closure && i.arg1 >= 0 && (i.arg1 as usize) < self.f.functions.len() {
                let idx = i.arg1 as usize;
                lines.push(format!("{ind}// closure {idx} used above:"));
                lines.push(format!("{ind}/* {} */", self.render_closure(idx, ind, self.closure_name(idx).as_deref()).replace("*/", "* /")));
            }
        }
        lines.join("\n") + "\n"
    }
}

enum Handler {
    Loop,
    If,
    AndOr,
    Switch,
}

fn has_continue(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Continue => true,
        Stmt::If(_, a, b) => has_continue(a) || has_continue(b),
        Stmt::Switch(_, arms) => arms.iter().any(|(_, b)| has_continue(b)),
        _ => false,
    })
}

// ------------------------------------------------------------------ statistics

#[derive(Default)]
struct Acc {
    fallback_blocks: usize,
    unresolved: usize,
    materialised: usize,
}

fn walk_expr(e: &X, acc: &mut Acc) {
    if let K::Reg { defined, .. } = e.k {
        if defined { acc.materialised += 1 } else { acc.unresolved += 1 }
    }
    for k in e.kids() {
        walk_expr(&k, acc);
    }
}

fn walk_stmts(stmts: &[Stmt], acc: &mut Acc, asm_pcs: &mut HashSet<usize>) {
    for s in stmts {
        match s {
            Stmt::Asm(lo, hi, _) => {
                acc.fallback_blocks += 1;
                asm_pcs.extend(*lo..*hi);
            }
            Stmt::Expr(e) | Stmt::Return(Some(e)) | Stmt::Local(_, Some(e)) => walk_expr(e, acc),
            Stmt::Assign(l, _, r) => {
                walk_expr(l, acc);
                walk_expr(r, acc);
            }
            Stmt::If(c, a, b) => {
                walk_expr(c, acc);
                walk_stmts(a, acc, asm_pcs);
                walk_stmts(b, acc, asm_pcs);
            }
            Stmt::While(c, b) => {
                walk_expr(c, acc);
                walk_stmts(b, acc, asm_pcs);
            }
            Stmt::For(init, cond, incr, body) => {
                if let Some(i) = init {
                    walk_stmts(std::slice::from_ref(i.as_ref()), acc, asm_pcs);
                }
                if let Some(c) = cond {
                    walk_expr(c, acc);
                }
                walk_stmts(std::slice::from_ref(incr.as_ref()), acc, asm_pcs);
                walk_stmts(body, acc, asm_pcs);
            }
            Stmt::Switch(v, arms) => {
                walk_expr(v, acc);
                for (val, body) in arms {
                    if let Some(val) = val {
                        walk_expr(val, acc);
                    }
                    walk_stmts(body, acc, asm_pcs);
                }
            }
            _ => {}
        }
    }
}

pub struct FuncStats {
    pub name: Option<String>,
    pub instructions: usize,
    pub fallback_blocks: usize,
    pub fallback_instructions: usize,
    pub unresolved_regs: usize,
    pub materialised_regs: usize,
    pub ops_total: OrderedMap<u64>,
    pub ops_fallback: OrderedMap<u64>,
}

fn func_stats(d: &FuncDecomp) -> FuncStats {
    let mut acc = Acc::default();
    let mut asm_pcs = HashSet::new();
    walk_stmts(&d.stmts, &mut acc, &mut asm_pcs);
    let (mut total, mut fb) = (OrderedMap::default(), OrderedMap::default());
    for (pc, i) in d.ins.iter().enumerate() {
        let n = OPS.get(i.op as usize).map(|s| s.to_string()).unwrap_or_else(|| i.op.to_string());
        total.add(&n, 1);
        if asm_pcs.contains(&pc) {
            fb.add(&n, 1);
        }
    }
    FuncStats {
        name: if d.f.name.ty == OT_STRING { Some(obj_str(&d.f.name)) } else { None },
        instructions: d.n,
        fallback_blocks: acc.fallback_blocks,
        fallback_instructions: asm_pcs.len(),
        unresolved_regs: acc.unresolved,
        materialised_regs: acc.materialised,
        ops_total: total,
        ops_fallback: fb,
    }
}

/// Decompiles a parsed script's root function: (text, per-function stats in Python's order).
pub fn decompile_func(f: &Func) -> (String, Vec<FuncStats>) {
    let mut d = FuncDecomp::new(f);
    d.decompile();
    let text = d.render_block(&d.stmts, "");
    let mut stats = vec![];
    fn collect(x: &FuncDecomp, out: &mut Vec<FuncStats>) {
        out.push(func_stats(x));
        for idx in 0..x.f.functions.len() {
            let c = x.child(idx);
            collect(&c, out);
        }
    }
    collect(&d, &mut stats);
    (text, stats)
}

pub fn header(source: &str) -> String {
    format!(
        "// {source} - decompiled by tools/squirrel_decompile.py\n\
         // Readable reconstruction of the game's Squirrel 2.2 bytecode. Edit it in DQXI Studio\n\
         // (Scripts) or rebuild with: python tools/script_build.py pack <this file> --area <pack>\n\
         // Functions you do not touch are copied back byte for byte; edited functions are\n\
         // compiled by tools/script_build.py. script.nut is the bit-exact annotated listing.\n\n"
    )
}

pub fn decompile_bytes(data: &[u8], source: &str) -> Result<(String, Vec<FuncStats>), String> {
    let f = crate::cnut::parse(data)?;
    let (text, stats) = decompile_func(&f);
    Ok((header(source) + &text, stats))
}

// ------------------------------------------------------------------ --all and the audit report

enum Row {
    Ok { source: String, output: String, functions: Vec<FuncStats> },
    Err { source: String, error: String },
}

/// `squirrel_decompile.py --all`: every `game_data/packs/**/*.cnut` -> `*.decompiled.nut` + audit report.
pub fn decompile_all(root: &std::path::Path, log: &(dyn Fn(String) + Sync)) -> std::io::Result<usize> {
    use rayon::prelude::*;
    let data = root.join("game_data");
    let mut srcs = crate::convert::rglob(&data.join("packs"), "cnut");
    // developer filter: DQXI_ONLY=<a,b> decompiles only matching files (quick checks)
    if let Some(only) = std::env::var_os("DQXI_ONLY") {
        let only = only.to_string_lossy().to_lowercase();
        srcs.retain(|s| only.split(',').any(|o| s.to_string_lossy().to_lowercase().contains(o)));
    }
    log(format!("Decompiling {} scripts...", srcs.len()));
    let rows: Vec<Row> = srcs
        .par_iter()
        .map(|src| {
            let rel = src.strip_prefix(&data).unwrap_or(src).to_string_lossy().replace('\\', "/");
            let mut out = root.join("game_assets").join("scripts").join(src.strip_prefix(&data).unwrap_or(src));
            out.set_extension("");
            out.set_extension("decompiled.nut");
            let bytes = match std::fs::read(src) {
                Ok(b) => b,
                Err(e) => return Row::Err { source: rel, error: format!("OSError: {e}") },
            };
            let res = std::panic::catch_unwind(|| decompile_bytes(&bytes, &rel));
            match res {
                Ok(Ok((text, functions))) => {
                    if let Some(p) = out.parent() {
                        let _ = crate::extract::mkdirs(p);
                    }
                    if let Err(e) = std::fs::write(&out, text.as_bytes()) {
                        return Row::Err { source: rel, error: format!("OSError: {e}") };
                    }
                    let output = out.strip_prefix(root).unwrap_or(&out).to_string_lossy().replace('\\', "/");
                    Row::Ok { source: rel, output, functions }
                }
                Ok(Err(e)) => Row::Err { source: rel, error: format!("ValueError: {e}") },
                Err(_) => Row::Err { source: rel, error: "Exception: decompiler crashed".into() },
            }
        })
        .collect();
    write_report(root, &rows, log)?;
    Ok(rows.iter().filter(|r| matches!(r, Row::Err { .. })).count())
}

fn write_report(root: &std::path::Path, rows: &[Row], log: &(dyn Fn(String) + Sync)) -> std::io::Result<()> {
    let (mut ops_total, mut ops_fb) = (OrderedMap::<u64>::default(), OrderedMap::<u64>::default());
    let (mut funcs, mut full, mut with_fb, mut with_unres) = (0usize, 0usize, 0usize, 0usize);
    let (mut insns, mut fb_insns, mut fb_blocks, mut unres, mut mat) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut scripts = vec![];
    let mut errors = vec![];
    for r in rows {
        match r {
            Row::Err { source, error } => {
                let mut e = Py::dict();
                e.set("source", source.as_str()).set("error", error.as_str());
                errors.push(e);
            }
            Row::Ok { source, output, functions } => {
                let (mut s_fb, mut s_unres) = (0, 0);
                for fs in functions {
                    funcs += 1;
                    insns += fs.instructions;
                    fb_insns += fs.fallback_instructions;
                    fb_blocks += fs.fallback_blocks;
                    unres += fs.unresolved_regs;
                    mat += fs.materialised_regs;
                    for (k, v) in fs.ops_total.iter() {
                        ops_total.add(k, *v);
                    }
                    for (k, v) in fs.ops_fallback.iter() {
                        ops_fb.add(k, *v);
                    }
                    if fs.fallback_blocks > 0 {
                        with_fb += 1;
                    }
                    if fs.unresolved_regs > 0 {
                        with_unres += 1;
                    }
                    if fs.fallback_blocks == 0 && fs.unresolved_regs == 0 {
                        full += 1;
                    }
                    s_fb += fs.fallback_blocks;
                    s_unres += fs.unresolved_regs;
                }
                let mut s = Py::dict();
                s.set("source", source.as_str())
                    .set("output", output.as_str())
                    .set("functions", functions.len())
                    .set("fallback_blocks", s_fb)
                    .set("unresolved_regs", s_unres)
                    .set(
                        "fallback_functions",
                        Py::List(functions.iter().filter(|f| f.fallback_blocks > 0).map(|f| f.name.clone().map(Py::Str).unwrap_or(Py::Null)).collect()),
                    );
                scripts.push(s);
            }
        }
    }
    let mut order: Vec<(String, u64)> = ops_total.iter().map(|(k, v)| (k.clone(), *v)).collect();
    order.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
    let mut per_op = Py::dict();
    for (op, total) in &order {
        let fb = ops_fb.get(op).copied().unwrap_or(0);
        let pct = 100.0 * (1.0 - fb as f64 / *total as f64);
        let mut v = Py::dict();
        v.set("total", *total).set("fallback", fb).set("structured_pct", format!("{pct:.3}").parse::<f64>().unwrap_or(pct));
        per_op.set(op, v);
    }
    let ok = rows.len() - errors.len();
    let mut rep = Py::dict();
    rep.set("tool", "tools/squirrel_decompile.py")
        .set("scripts", rows.len())
        .set("scripts_ok", ok)
        .set("errors", Py::List(errors.clone()))
        .set("functions", funcs)
        .set("functions_fully_structured", full)
        .set("functions_with_fallback", with_fb)
        .set("functions_with_unresolved_regs", with_unres)
        .set("instructions", insns)
        .set("fallback_instructions", fb_insns)
        .set("fallback_blocks", fb_blocks)
        .set("unresolved_register_reads", unres)
        .set("materialised_registers", mat)
        .set("per_opcode", per_op)
        .set("per_script", Py::List(scripts));
    let audit = root.join("audit");
    crate::extract::mkdirs(&audit)?;
    crate::extract::write_text(&audit.join("SCRIPT_DECOMPILE.json"), &crate::json::dumps_indent2(&rep))?;
    crate::extract::write_text(&audit.join("SCRIPT_DECOMPILE.md"), &report_markdown(&rep))?;
    log(format!(
        "{ok}/{} scripts, {full}/{funcs} functions fully structured, {fb_blocks} fallback blocks ({fb_insns}/{insns} instructions), {unres} unresolved register reads",
        rows.len()
    ));
    log("  -> audit/SCRIPT_DECOMPILE.json, audit/SCRIPT_DECOMPILE.md".into());
    Ok(())
}

fn thousands(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

fn report_markdown(rep: &Py) -> String {
    let int = |k: &str| match rep.get(k) {
        Some(Py::Int(i)) => *i,
        _ => 0,
    };
    let pct = |a: i64, b: i64| format!("{}%", crate::pyrepr::fixed(100.0 * a as f64 / b.max(1) as f64, 2));
    let mut lines: Vec<String> = vec![
        "# Squirrel script decompilation coverage".into(),
        "".into(),
        "Generated by `python tools/squirrel_decompile.py --all`. Output: `game_assets/scripts/packs/script/<name>/script.decompiled.nut` (editable source, rebuilt by `tools/script_build.py`).".into(),
        "".into(),
        "| Metric | Value |".into(),
        "|---|---|".into(),
        format!("| Scripts decompiled without exception | {} / {} |", int("scripts_ok"), int("scripts")),
        format!(
            "| Functions fully structured (no fallback, no `$rN`) | {} / {} ({}) |",
            int("functions_fully_structured"),
            int("functions"),
            pct(int("functions_fully_structured"), int("functions"))
        ),
        format!("| Functions with an ASM fallback block | {} |", int("functions_with_fallback")),
        format!("| Functions with unresolved `$rN` reads | {} |", int("functions_with_unresolved_regs")),
        format!("| ASM fallback blocks | {} |", int("fallback_blocks")),
        format!(
            "| Instructions inside fallback blocks | {} / {} ({}) |",
            int("fallback_instructions"),
            int("instructions"),
            pct(int("fallback_instructions"), int("instructions"))
        ),
        format!("| Unresolved register reads (`$rN` with no definition) | {} |", int("unresolved_register_reads")),
        format!("| Materialised temporaries (`$rN = ...`) | {} |", int("materialised_registers")),
        "".into(),
        "## Per opcode".into(),
        "".into(),
        "| Opcode | Total | In fallback | Structured |".into(),
        "|---|---:|---:|---:|".into(),
    ];
    if let Some(Py::Dict(ops)) = rep.get("per_opcode") {
        for (op, v) in ops {
            let g = |k: &str| match v.get(k) {
                Some(Py::Int(i)) => *i,
                _ => 0,
            };
            let p = match v.get("structured_pct") {
                Some(Py::Float(f)) => crate::pyrepr::float_repr(*f),
                _ => "0".into(),
            };
            lines.push(format!("| {op} | {} | {} | {p}% |", thousands(g("total")), thousands(g("fallback"))));
        }
    }
    let empty = vec![];
    let scripts = match rep.get("per_script") {
        Some(Py::List(l)) => l,
        _ => &empty,
    };
    let fb: Vec<&Py> = scripts
        .iter()
        .filter(|s| matches!(s.get("fallback_blocks"), Some(Py::Int(i)) if *i != 0) || matches!(s.get("unresolved_regs"), Some(Py::Int(i)) if *i != 0))
        .collect();
    lines.push("".into());
    lines.push(format!("## Scripts with fallback blocks or unresolved registers ({})", fb.len()));
    lines.push("".into());
    if fb.is_empty() {
        lines.push("None.".into());
    } else {
        lines.push("| Script | Fallback blocks | Unresolved regs | Functions with fallback |".into());
        lines.push("|---|---:|---:|---|".into());
        for s in fb {
            let st = |k: &str| match s.get(k) {
                Some(Py::Str(t)) => t.clone(),
                Some(Py::Int(i)) => i.to_string(),
                _ => String::new(),
            };
            let names: Vec<String> = match s.get("fallback_functions") {
                Some(Py::List(l)) => l.iter().map(|n| if let Py::Str(t) = n { t.clone() } else { "None".into() }).collect(),
                _ => vec![],
            };
            let names = if names.is_empty() { "-".to_string() } else { names.join(", ") };
            lines.push(format!("| {} | {} | {} | {names} |", st("source"), st("fallback_blocks"), st("unresolved_regs")));
        }
    }
    if let Some(Py::List(errs)) = rep.get("errors")
        && !errs.is_empty() {
            lines.push("".into());
            lines.push("## Errors".into());
            lines.push("".into());
            for e in errs {
                let g = |k: &str| if let Some(Py::Str(t)) = e.get(k) { t.clone() } else { String::new() };
                lines.push(format!("- {}: {}", g("source"), g("error")));
            }
        }
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_like_python() {
        // python: fmt_float(struct.unpack('<f', struct.pack('<f', x))[0]) for 0.1, 1.0, 1e-7, 123456.0, -2.5
        let f = |x: f32| fmt_float(x as f64);
        assert_eq!(f(0.1), "0.1");
        assert_eq!(f(1.0), "1.0");
        assert_eq!(f(1e-7), "1e-07");
        assert_eq!(f(123456.0), "123456.0");
        assert_eq!(f(-2.5), "-2.5");
    }

    #[test]
    fn cpython_set_order() {
        // python: list({3, 9}), list({r for r in set({20: 0, 3: 0}) | set({9: 0})})
        let mut s = PySet::new();
        s.add(3);
        s.add(9);
        assert_eq!(s.iter(), vec![9, 3]);
        let u = PySet::union(&PySet::from_keys(&[20, 3]), &PySet::from_keys(&[9]));
        let mut c = PySet::new();
        for r in u.iter() {
            c.add(r);
        }
        assert_eq!(c.iter(), vec![9, 3, 20]);
    }
}
