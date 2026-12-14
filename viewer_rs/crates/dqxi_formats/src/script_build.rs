//! Edit and rebuild DQXI Squirrel scripts: port of `tools/script_build.py` (RP3e).
//!
//! Two editing levels, both built back to a `.cnut`:
//! * `source`: `script.decompiled.nut` (the decompiler's readable subset) is parsed and compiled; functions whose
//!   AST is unchanged are copied byte for byte from the original script.
//! * `asm`: `script.nut`, the annotated disassembly, assembled by `cnut::assemble_nut` (bit-exact).
//!
//! Every Python behaviour the output depends on is kept: register allocation, literal order, line info,
//! local-variable ranges, reuse matching by unique name, the validation messages and the verify / index reports.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::cnut::{self, op, Func, Insn, Obj, Val, OPS, OT_BOOL, OT_FLOAT, OT_INTEGER, OT_NULL, OT_STRING};
use crate::json::{self, Py};
use crate::level_tools::{self as lt, Exit, R};
use crate::pyrepr::{float_repr, str_repr};

pub const MAX_STACK: i64 = 0xFF;

// ---------------------------------------------------------------------------------------------- errors

/// `BuildError` (a source / assembly problem shown to the editor) or, with `exc`, any other Python exception.
#[derive(Clone, Debug)]
pub struct BuildError {
    pub message: String,
    /// 0 = no line
    pub line: i64,
    /// the Python exception type when this stands for something other than `BuildError`
    pub exc: Option<&'static str>,
}

impl BuildError {
    pub fn new(message: impl Into<String>, line: i64) -> BuildError {
        BuildError { message: message.into(), line, exc: None }
    }
    pub fn plain(message: impl Into<String>) -> BuildError {
        BuildError::new(message, 0)
    }
    pub fn other(exc: &'static str, message: impl Into<String>) -> BuildError {
        BuildError { message: message.into(), line: 0, exc: Some(exc) }
    }
    /// `BuildError.text()` (also `str(exc)`).
    pub fn text(&self) -> String {
        if self.line != 0 { format!("line {}: {}", self.line, self.message) } else { self.message.clone() }
    }
    pub fn type_name(&self) -> &'static str {
        self.exc.unwrap_or("BuildError")
    }
}

type B<T> = Result<T, BuildError>;

// ---------------------------------------------------------------------------------------------- lexer

const KEYWORDS: [&str; 37] = [
    "while", "do", "if", "else", "break", "continue", "return", "null", "function", "local", "for", "foreach", "in", "typeof",
    "delegate", "clone", "switch", "case", "default", "this", "parent", "class", "extends", "constructor", "instanceof", "yield",
    "try", "catch", "throw", "resume", "true", "false", "static", "vargc", "vargv", "enum", "const",
];

// longest first so `>>>=` never lexes as `>>` + `>=`
const OPERATORS: [&str; 49] = [
    ">>>=", "<<=", ">>=", "...", ">>>", "==", "!=", "<=", ">=", "&&", "||", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=",
    "^=", "<-", "::", "<<", ">>", "{", "}", "(", ")", "[", "]", ";", ",", ".", ":", "?", "~", "!", "+", "-", "*", "/", "%", "&",
    "|", "^", "<", ">", "=",
];

fn is_keyword(w: &str) -> bool {
    KEYWORDS.contains(&w)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Id,
    Kw,
    Num,
    Str,
    Op,
    Eof,
}

#[derive(Clone, Debug)]
enum TV {
    S(String),
    I(i128),
    F(f64),
    None,
}

#[derive(Clone, Debug)]
struct Tok {
    kind: Kind,
    value: TV,
    line: i64,
}

impl Tok {
    /// `tok.value == text` (any kind whose value is a string)
    fn is(&self, text: &str) -> bool {
        matches!(&self.value, TV::S(s) if s == text)
    }
    fn s(&self) -> &str {
        match &self.value {
            TV::S(s) => s,
            _ => "",
        }
    }
    /// `repr(tok.value)`
    fn repr(&self) -> String {
        match &self.value {
            TV::S(s) => str_repr(s),
            TV::I(i) => i.to_string(),
            TV::F(f) => float_repr(*f),
            TV::None => "None".into(),
        }
    }
}

fn hex_value(s: &str) -> Option<u32> {
    // int(text, 16) of a two-character slice: surrounding whitespace and a sign are allowed
    let t = s.trim();
    let (neg, body) = match t.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(body, 16).ok()?;
    if neg && v != 0 { None } else { Some(v) }
}

fn lex(text: &str) -> B<Vec<Tok>> {
    let t: Vec<char> = text.chars().collect();
    let n = t.len();
    let mut i = 0usize;
    let mut line = 1i64;
    let mut out = Vec::new();
    // `_advance`: only the line counter matters for the output
    let adv = |i: &mut usize, line: &mut i64, count: usize| {
        for _ in 0..count {
            if *i < n && t[*i] == '\n' {
                *line += 1;
            }
            *i += 1;
        }
    };
    while i < n {
        let c = t[i];
        if matches!(c, ' ' | '\t' | '\r' | '\n') {
            adv(&mut i, &mut line, 1);
            continue;
        }
        if c == '/' && i + 1 < n && t[i + 1] == '/' {
            while i < n && t[i] != '\n' {
                adv(&mut i, &mut line, 1);
            }
            continue;
        }
        if c == '/' && i + 1 < n && t[i + 1] == '*' {
            let start = line;
            adv(&mut i, &mut line, 2);
            while i + 1 < n && !(t[i] == '*' && t[i + 1] == '/') {
                adv(&mut i, &mut line, 1);
            }
            if i + 1 >= n {
                return Err(BuildError::new("unterminated block comment", start));
            }
            adv(&mut i, &mut line, 2);
            continue;
        }
        let tl = line;
        if c.is_alphabetic() || c == '_' || (c == '$' && i + 1 < n && t[i + 1].is_ascii_digit()) {
            let mut j = i + 1;
            while j < n && (t[j].is_alphanumeric() || t[j] == '_') {
                j += 1;
            }
            let word: String = t[i..j].iter().collect();
            { let k = j - i; adv(&mut i, &mut line, k); }
            let kind = if is_keyword(&word) { Kind::Kw } else { Kind::Id };
            out.push(Tok { kind, value: TV::S(word), line: tl });
            continue;
        }
        if c.is_ascii_digit() {
            let mut j = i;
            let mut is_float = false;
            let value;
            if j + 1 < n && t[j] == '0' && (t[j + 1] == 'x' || t[j + 1] == 'X') {
                j += 2;
                while j < n && (t[j].is_ascii_digit() || "abcdef".contains(t[j].to_ascii_lowercase()) && t[j].is_ascii()) {
                    j += 1;
                }
                let raw: String = t[i..j].iter().collect();
                let v = i128::from_str_radix(&raw[2..], 16)
                    .map_err(|_| BuildError::other("ValueError", format!("invalid literal for int() with base 16: {}", str_repr(&raw))))?;
                value = TV::I(v);
            } else {
                while j < n && (t[j].is_ascii_digit() || t[j] == '.') {
                    if t[j] == '.' {
                        is_float = true;
                    }
                    j += 1;
                }
                if j < n && (t[j] == 'e' || t[j] == 'E') {
                    is_float = true;
                    j += 1;
                    if j < n && (t[j] == '+' || t[j] == '-') {
                        j += 1;
                    }
                    while j < n && t[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                let raw: String = t[i..j].iter().collect();
                if is_float {
                    let f = lt::py_float(&raw)
                        .ok_or_else(|| BuildError::other("ValueError", format!("could not convert string to float: {}", str_repr(&raw))))?;
                    value = TV::F(f);
                } else {
                    let v: i128 = raw
                        .parse()
                        .map_err(|_| BuildError::other("ValueError", format!("invalid literal for int() with base 10: {}", str_repr(&raw))))?;
                    value = TV::I(v);
                }
            }
            { let k = j - i; adv(&mut i, &mut line, k); }
            out.push(Tok { kind: Kind::Num, value, line: tl });
            continue;
        }
        if c == '"' {
            let mut j = i + 1;
            let mut buf = String::new();
            while j < n && t[j] != '"' {
                if t[j] == '\\' && j + 1 < n {
                    let esc = t[j + 1];
                    if esc == 'x' && j + 3 < n {
                        let hex: String = t[j + 2..j + 4].iter().collect();
                        if let Some(v) = hex_value(&hex)
                            && let Some(ch) = char::from_u32(v) {
                                buf.push(ch);
                                j += 4;
                                continue;
                            }
                    }
                    let simple = match esc {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        '0' => '\0',
                        'a' => '\x07',
                        'b' => '\x08',
                        'v' => '\x0b',
                        'f' => '\x0c',
                        other => other,
                    };
                    buf.push(simple);
                    j += 2;
                    continue;
                }
                if t[j] == '\n' {
                    return Err(BuildError::new("unterminated string literal", tl));
                }
                buf.push(t[j]);
                j += 1;
            }
            if j >= n {
                return Err(BuildError::new("unterminated string literal", tl));
            }
            { let k = j + 1 - i; adv(&mut i, &mut line, k); }
            out.push(Tok { kind: Kind::Str, value: TV::S(buf), line: tl });
            continue;
        }
        let mut found = false;
        for o in OPERATORS {
            let oc: Vec<char> = o.chars().collect();
            if i + oc.len() <= n && t[i..i + oc.len()] == oc[..] {
                adv(&mut i, &mut line, oc.len());
                out.push(Tok { kind: Kind::Op, value: TV::S(o.to_string()), line: tl });
                found = true;
                break;
            }
        }
        if !found {
            return Err(BuildError::new(format!("unexpected character {}", str_repr(&c.to_string())), tl));
        }
    }
    out.push(Tok { kind: Kind::Eof, value: TV::None, line });
    Ok(out)
}

// ---------------------------------------------------------------------------------------------- AST

#[derive(Clone, Debug)]
pub enum CVal {
    Int(i128),
    Float(f64),
    Bool(bool),
    Str(String),
    Null,
}

#[derive(Clone, Debug)]
pub enum E {
    Const { v: CVal, ty: u32, line: i64 },
    Name { name: String, line: i64 },
    Root { line: i64 },
    Member { obj: Box<E>, key: Box<E>, computed: bool, line: i64 },
    Call { callee: Box<E>, args: Vec<E>, line: i64 },
    Unary { op: String, e: Box<E>, line: i64 },
    Postfix { op: String, e: Box<E>, line: i64 },
    Bin { op: String, l: Box<E>, r: Box<E>, line: i64 },
    Tern { c: Box<E>, t: Box<E>, o: Box<E>, line: i64 },
    Assign { target: Box<E>, op: String, value: Box<E>, line: i64 },
    Table { entries: Vec<(Option<E>, E)>, line: i64 },
    Array { items: Vec<E>, line: i64 },
    Closure { func: Box<FuncNode>, line: i64 },
    Delegate { parent: Box<E>, table: Box<E>, line: i64 },
    Vargc { line: i64 },
    Vargv { index: Box<E>, line: i64 },
}

impl E {
    pub fn line(&self) -> i64 {
        match self {
            E::Const { line, .. }
            | E::Name { line, .. }
            | E::Root { line }
            | E::Member { line, .. }
            | E::Call { line, .. }
            | E::Unary { line, .. }
            | E::Postfix { line, .. }
            | E::Bin { line, .. }
            | E::Tern { line, .. }
            | E::Assign { line, .. }
            | E::Table { line, .. }
            | E::Array { line, .. }
            | E::Closure { line, .. }
            | E::Delegate { line, .. }
            | E::Vargc { line }
            | E::Vargv { line, .. } => *line,
        }
    }
    fn str_const(s: String, line: i64) -> E {
        E::Const { v: CVal::Str(s), ty: OT_STRING, line }
    }
}

#[derive(Clone, Debug)]
pub struct FuncNode {
    /// identity of the node (Python's `id(func)`)
    pub uid: usize,
    pub name: Option<String>,
    pub params: Vec<String>,
    pub varparams: bool,
    pub body: Vec<S>,
    pub line: i64,
}

#[derive(Clone, Debug)]
pub enum S {
    Expr { e: E, line: i64 },
    Local { name: String, init: Option<E>, line: i64 },
    /// `AssignStmt`: `a` is always an `E::Assign`
    Assign { a: E, line: i64 },
    If { cond: E, then: Vec<S>, other: Vec<S>, line: i64 },
    While { cond: Option<E>, body: Vec<S>, line: i64 },
    For { init: Option<Box<S>>, cond: Option<E>, incr: Option<Box<S>>, body: Vec<S>, line: i64 },
    Switch { subject: E, arms: Vec<(Option<E>, Vec<S>)>, line: i64 },
    Break { line: i64 },
    Continue { line: i64 },
    Return { value: Option<E>, line: i64 },
    FuncDecl { func: Box<FuncNode>, line: i64 },
    Delegate { e: E, line: i64 },
}

impl S {
    fn line(&self) -> i64 {
        match self {
            S::Expr { line, .. }
            | S::Local { line, .. }
            | S::Assign { line, .. }
            | S::If { line, .. }
            | S::While { line, .. }
            | S::For { line, .. }
            | S::Switch { line, .. }
            | S::Break { line }
            | S::Continue { line }
            | S::Return { line, .. }
            | S::FuncDecl { line, .. }
            | S::Delegate { line, .. } => *line,
        }
    }
}

// ---------------------------------------------------------------------------------------------- structural keys

/// The Python `key()` tuples: two function nodes with the same key compile to the same bytecode.
#[derive(Clone, Debug, PartialEq)]
pub enum K {
    S(String),
    I(i128),
    B(bool),
    F([u8; 4]),
    N,
    T(Vec<K>),
}

fn ks(s: &str) -> K {
    K::S(s.to_string())
}

fn f32_bytes(v: f64) -> [u8; 4] {
    (v as f32).to_le_bytes()
}

fn opt_key(e: &Option<E>) -> K {
    e.as_ref().map(key_e).unwrap_or(K::N)
}

fn body_key(b: &[S]) -> K {
    K::T(b.iter().map(key_s).collect())
}

pub fn key_e(e: &E) -> K {
    match e {
        E::Const { v, ty, .. } => {
            let val = if *ty == OT_FLOAT {
                let f = match v {
                    CVal::Float(f) => *f,
                    CVal::Int(i) => *i as f64,
                    CVal::Bool(b) => *b as i32 as f64,
                    _ => 0.0,
                };
                K::F(f32_bytes(f))
            } else {
                match v {
                    CVal::Int(i) => K::I(*i),
                    CVal::Float(f) => K::F(f32_bytes(*f)),
                    CVal::Bool(b) => K::B(*b),
                    CVal::Str(s) => K::S(s.clone()),
                    CVal::Null => K::N,
                }
            };
            K::T(vec![ks("c"), K::I(*ty as i128), val])
        }
        E::Name { name, .. } => K::T(vec![ks("n"), K::S(name.clone())]),
        E::Root { .. } => K::T(vec![ks("root")]),
        E::Member { obj, key, computed, .. } => K::T(vec![ks("m"), key_e(obj), key_e(key), K::B(*computed)]),
        E::Call { callee, args, .. } => K::T(vec![ks("call"), key_e(callee), K::T(args.iter().map(key_e).collect())]),
        E::Unary { op, e, .. } => K::T(vec![ks("u"), K::S(op.clone()), key_e(e)]),
        E::Postfix { op, e, .. } => K::T(vec![ks("p"), K::S(op.clone()), key_e(e)]),
        E::Bin { op, l, r, .. } => K::T(vec![ks("b"), K::S(op.clone()), key_e(l), key_e(r)]),
        E::Tern { c, t, o, .. } => K::T(vec![ks("?"), key_e(c), key_e(t), key_e(o)]),
        E::Assign { target, op, value, .. } => K::T(vec![ks("="), key_e(target), K::S(op.clone()), key_e(value)]),
        E::Table { entries, .. } => K::T(vec![
            ks("t"),
            K::T(entries.iter().map(|(k, v)| K::T(vec![k.as_ref().map(key_e).unwrap_or(K::N), key_e(v)])).collect()),
        ]),
        E::Array { items, .. } => K::T(vec![ks("a"), K::T(items.iter().map(key_e).collect())]),
        E::Closure { func, .. } => K::T(vec![ks("f"), key_f(func)]),
        E::Delegate { parent, table, .. } => K::T(vec![ks("d"), key_e(parent), key_e(table)]),
        E::Vargc { .. } => K::T(vec![ks("vargc")]),
        E::Vargv { index, .. } => K::T(vec![ks("vargv"), key_e(index)]),
    }
}

pub fn key_f(f: &FuncNode) -> K {
    K::T(vec![
        ks("fn"),
        f.name.as_ref().map(|n| K::S(n.clone())).unwrap_or(K::N),
        K::T(f.params.iter().map(|p| K::S(p.clone())).collect()),
        K::B(f.varparams),
        body_key(&f.body),
    ])
}

pub fn key_s(s: &S) -> K {
    match s {
        S::Expr { e, .. } => K::T(vec![ks("expr"), key_e(e)]),
        S::Local { name, init, .. } => K::T(vec![ks("local"), K::S(name.clone()), opt_key(init)]),
        S::Assign { a, .. } => K::T(vec![ks("assignstmt"), key_e(a)]),
        S::If { cond, then, other, .. } => K::T(vec![ks("if"), key_e(cond), body_key(then), body_key(other)]),
        S::While { cond, body, .. } => K::T(vec![ks("while"), opt_key(cond), body_key(body)]),
        S::For { init, cond, incr, body, .. } => K::T(vec![
            ks("for"),
            init.as_ref().map(|s| key_s(s)).unwrap_or(K::N),
            opt_key(cond),
            incr.as_ref().map(|s| key_s(s)).unwrap_or(K::N),
            body_key(body),
        ]),
        S::Switch { subject, arms, .. } => K::T(vec![
            ks("switch"),
            key_e(subject),
            K::T(arms.iter().map(|(v, b)| K::T(vec![opt_key(v), body_key(b)])).collect()),
        ]),
        S::Break { .. } => K::T(vec![ks("break")]),
        S::Continue { .. } => K::T(vec![ks("continue")]),
        S::Return { value, .. } => K::T(vec![ks("return"), opt_key(value)]),
        S::FuncDecl { func, .. } => K::T(vec![ks("funcdecl"), key_f(func)]),
        S::Delegate { e, .. } => K::T(vec![ks("delegatestmt"), key_e(e)]),
    }
}

/// `_semantic_key`: `this.x` / `this["x"]` normalised to the free name `x`.
pub fn semantic_key(f: &FuncNode) -> K {
    fn norm(k: K) -> K {
        match k {
            K::T(items) => {
                if items.len() >= 3 && items[0] == ks("m") && items[1] == K::T(vec![ks("n"), ks("this")])
                    && let K::T(c) = &items[2]
                        && c.len() >= 2 && c[0] == ks("c") && c[1] == K::I(OT_STRING as i128) {
                            return K::T(vec![ks("n"), c.get(2).cloned().unwrap_or(K::N)]);
                        }
                K::T(items.into_iter().map(norm).collect())
            }
            other => other,
        }
    }
    norm(key_f(f))
}

// ---------------------------------------------------------------------------------------------- parser

const ASSIGN_OPS: [&str; 13] = ["=", "<-", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>=", ">>>="];

fn bin_prec(op: &str) -> Option<i32> {
    Some(match op {
        "||" => 1,
        "&&" => 2,
        "|" => 3,
        "^" => 4,
        "&" => 5,
        "==" | "!=" => 6,
        "<" | "<=" | ">" | ">=" | "in" | "instanceof" => 7,
        "<<" | ">>" | ">>>" => 8,
        "+" | "-" => 9,
        "*" | "/" | "%" => 10,
        _ => return None,
    })
}

struct Parser {
    toks: Vec<Tok>,
    i: usize,
    uid: usize,
}

impl Parser {
    fn tok(&self) -> &Tok {
        &self.toks[self.i]
    }
    fn peek(&self, n: usize) -> &Tok {
        &self.toks[(self.i + n).min(self.toks.len() - 1)]
    }
    fn at(&self, v: &str) -> bool {
        let t = self.tok();
        t.is(v) && matches!(t.kind, Kind::Op | Kind::Kw)
    }
    fn accept(&mut self, v: &str) -> bool {
        if self.at(v) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, v: &str) -> B<Tok> {
        if !self.at(v) {
            return Err(BuildError::new(format!("expected {}, found {}", str_repr(v), self.tok().repr()), self.tok().line));
        }
        let t = self.tok().clone();
        self.i += 1;
        Ok(t)
    }
    fn expect_id(&mut self) -> B<Tok> {
        if self.tok().kind != Kind::Id {
            return Err(BuildError::new(format!("expected an identifier, found {}", self.tok().repr()), self.tok().line));
        }
        let t = self.tok().clone();
        self.i += 1;
        Ok(t)
    }
    fn optional_semi(&mut self) {
        self.accept(";");
    }
    fn eof(&self) -> bool {
        self.tok().kind == Kind::Eof
    }
    fn as_stmt(e: E, line: i64) -> S {
        if matches!(e, E::Assign { .. }) { S::Assign { a: e, line } } else { S::Expr { e, line } }
    }
    fn next_uid(&mut self) -> usize {
        self.uid += 1;
        self.uid
    }

    fn parse_module(&mut self) -> B<FuncNode> {
        let body = self.parse_stmts(None)?;
        if !self.eof() {
            return Err(BuildError::new(format!("unexpected {} after the script body", self.tok().repr()), self.tok().line));
        }
        Ok(FuncNode { uid: self.next_uid(), name: None, params: vec![], varparams: false, body, line: 1 })
    }

    fn parse_block(&mut self) -> B<Vec<S>> {
        self.expect("{")?;
        let body = self.parse_stmts(Some("}"))?;
        self.expect("}")?;
        Ok(body)
    }

    fn parse_stmts(&mut self, stop: Option<&str>) -> B<Vec<S>> {
        let mut out = vec![];
        loop {
            if let Some(s) = stop
                && self.at(s) {
                    break;
                }
            if self.eof() {
                if let Some(s) = stop {
                    return Err(BuildError::new(format!("expected {} before end of file", str_repr(s)), self.tok().line));
                }
                break;
            }
            out.push(self.parse_stmt()?);
        }
        Ok(out)
    }

    fn parse_stmt(&mut self) -> B<S> {
        let line = self.tok().line;
        if self.at("{") {
            // a bare block (the decompiler keeps braces on control bodies)
            let body = self.parse_block()?;
            return Ok(S::If { cond: E::Const { v: CVal::Bool(true), ty: OT_BOOL, line }, then: body, other: vec![], line });
        }
        if self.at("if") {
            self.i += 1;
            self.expect("(")?;
            let cond = self.parse_expr()?;
            self.expect(")")?;
            let then = self.parse_stmt_body()?;
            let mut other = vec![];
            if self.accept("else") {
                other = if self.at("if") { vec![self.parse_stmt()?] } else { self.parse_stmt_body()? };
            }
            return Ok(S::If { cond, then, other, line });
        }
        if self.at("while") {
            self.i += 1;
            self.expect("(")?;
            let cond = self.parse_expr()?;
            self.expect(")")?;
            let body = self.parse_stmt_body()?;
            return Ok(S::While { cond: Some(cond), body, line });
        }
        if self.at("for") {
            self.i += 1;
            self.expect("(")?;
            let mut init = None;
            if !self.at(";") {
                init = Some(Box::new(if self.at("local") {
                    self.parse_local(false)?
                } else {
                    let e = self.parse_assignment_expr()?;
                    Parser::as_stmt(e, line)
                }));
            }
            self.expect(";")?;
            let cond = if self.at(";") { None } else { Some(self.parse_expr()?) };
            self.expect(";")?;
            let mut incr = None;
            if !self.at(")") {
                let e = self.parse_assignment_expr()?;
                incr = Some(Box::new(Parser::as_stmt(e, line)));
            }
            self.expect(")")?;
            let body = self.parse_stmt_body()?;
            return Ok(S::For { init, cond, incr, body, line });
        }
        if self.at("switch") {
            self.i += 1;
            self.expect("(")?;
            let subject = self.parse_expr()?;
            self.expect(")")?;
            self.expect("{")?;
            let mut arms = vec![];
            while !self.at("}") && !self.eof() {
                let value = if self.accept("case") {
                    let v = self.parse_expr()?;
                    self.expect(":")?;
                    Some(v)
                } else if self.accept("default") {
                    self.expect(":")?;
                    None
                } else {
                    return Err(BuildError::new(format!("expected case/default, found {}", self.tok().repr()), self.tok().line));
                };
                let mut body = vec![];
                while !self.at("case") && !self.at("default") && !self.at("}") && !self.eof() {
                    body.push(self.parse_stmt()?);
                }
                arms.push((value, body));
            }
            self.expect("}")?;
            return Ok(S::Switch { subject, arms, line });
        }
        if self.at("break") {
            self.i += 1;
            self.optional_semi();
            return Ok(S::Break { line });
        }
        if self.at("continue") {
            self.i += 1;
            self.optional_semi();
            return Ok(S::Continue { line });
        }
        if self.at("return") {
            self.i += 1;
            let value = if self.at(";") || self.at("}") { None } else { Some(self.parse_expr()?) };
            self.optional_semi();
            return Ok(S::Return { value, line });
        }
        if self.at("local") {
            return self.parse_local(true);
        }
        if self.at("function") && matches!(self.peek(1).kind, Kind::Id | Kind::Kw) && self.peek(2).is("(") {
            let f = self.parse_function(false)?;
            return Ok(S::FuncDecl { func: Box::new(f), line });
        }
        if self.at("delegate") {
            let e = self.parse_expr()?;
            self.optional_semi();
            return Ok(S::Delegate { e, line });
        }
        let e = self.parse_assignment_expr()?;
        self.optional_semi();
        Ok(Parser::as_stmt(e, line))
    }

    fn parse_stmt_body(&mut self) -> B<Vec<S>> {
        if self.at("{") { self.parse_block() } else { Ok(vec![self.parse_stmt()?]) }
    }

    fn parse_local(&mut self, consume_semi: bool) -> B<S> {
        let line = self.expect("local")?.line;
        let name = self.expect_id()?.s().to_string();
        let mut init = None;
        if self.accept("=") {
            init = Some(self.parse_expr()?);
        }
        if consume_semi {
            self.optional_semi();
        }
        Ok(S::Local { name, init, line })
    }

    fn parse_expr(&mut self) -> B<E> {
        self.parse_assignment_expr()
    }

    fn parse_assignment_expr(&mut self) -> B<E> {
        let left = self.parse_ternary()?;
        if self.tok().kind == Kind::Op && ASSIGN_OPS.contains(&self.tok().s()) {
            let op = self.tok().s().to_string();
            let line = self.tok().line;
            self.i += 1;
            let right = self.parse_assignment_expr()?;
            if !matches!(left, E::Name { .. } | E::Member { .. }) {
                return Err(BuildError::new("assignment target must be a name or a table slot", line));
            }
            return Ok(E::Assign { target: Box::new(left), op, value: Box::new(right), line });
        }
        Ok(left)
    }

    fn parse_ternary(&mut self) -> B<E> {
        let cond = self.parse_binary(1)?;
        if self.accept("?") {
            let t = self.parse_assignment_expr()?;
            self.expect(":")?;
            let o = self.parse_assignment_expr()?;
            let line = cond.line();
            return Ok(E::Tern { c: Box::new(cond), t: Box::new(t), o: Box::new(o), line });
        }
        Ok(cond)
    }

    fn parse_binary(&mut self, min_prec: i32) -> B<E> {
        let mut left = self.parse_unary()?;
        loop {
            let tok = self.tok().clone();
            if !matches!(tok.kind, Kind::Op | Kind::Kw) {
                break;
            }
            let Some(prec) = bin_prec(tok.s()) else { break };
            if prec < min_prec {
                break;
            }
            self.i += 1;
            let right = self.parse_binary(prec + 1)?;
            left = E::Bin { op: tok.s().to_string(), l: Box::new(left), r: Box::new(right), line: tok.line };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> B<E> {
        let tok = self.tok().clone();
        let opkw = matches!(tok.kind, Kind::Op | Kind::Kw);
        if opkw && ["!", "-", "+", "~", "typeof", "clone", "delete"].contains(&tok.s()) {
            self.i += 1;
            let e = self.parse_unary()?;
            return Ok(E::Unary { op: tok.s().to_string(), e: Box::new(e), line: tok.line });
        }
        if tok.kind == Kind::Op && (tok.is("++") || tok.is("--")) {
            self.i += 1;
            let e = self.parse_unary()?;
            return Ok(E::Unary { op: tok.s().to_string(), e: Box::new(e), line: tok.line });
        }
        if tok.kind == Kind::Kw && tok.is("delegate") {
            self.i += 1;
            let parent = self.parse_ternary()?;
            self.expect(":")?;
            let table = self.parse_ternary()?;
            return Ok(E::Delegate { parent: Box::new(parent), table: Box::new(table), line: tok.line });
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> B<E> {
        let mut e = self.parse_primary()?;
        loop {
            if self.accept(".") {
                let key = self.expect_id()?;
                e = E::Member { obj: Box::new(e), key: Box::new(E::str_const(key.s().to_string(), key.line)), computed: false, line: key.line };
            } else if self.accept("[") {
                let index = self.parse_expr()?;
                self.expect("]")?;
                let line = e.line();
                e = E::Member { obj: Box::new(e), key: Box::new(index), computed: true, line };
            } else if self.accept("(") {
                let mut args = vec![];
                if !self.at(")") {
                    loop {
                        args.push(self.parse_expr()?);
                        if !self.accept(",") {
                            break;
                        }
                    }
                }
                self.expect(")")?;
                let line = e.line();
                e = E::Call { callee: Box::new(e), args, line };
            } else if self.tok().kind == Kind::Op && (self.tok().is("++") || self.tok().is("--")) {
                let op = self.tok().s().to_string();
                self.i += 1;
                let line = e.line();
                e = E::Postfix { op, e: Box::new(e), line };
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn parse_primary(&mut self) -> B<E> {
        let tok = self.tok().clone();
        let line = tok.line;
        if tok.kind == Kind::Num {
            self.i += 1;
            return Ok(match tok.value {
                TV::F(f) => E::Const { v: CVal::Float(f), ty: OT_FLOAT, line },
                TV::I(i) => E::Const { v: CVal::Int(i), ty: OT_INTEGER, line },
                _ => unreachable!(),
            });
        }
        if tok.kind == Kind::Str {
            self.i += 1;
            return Ok(E::str_const(tok.s().to_string(), line));
        }
        if tok.is("true") {
            self.i += 1;
            return Ok(E::Const { v: CVal::Bool(true), ty: OT_BOOL, line });
        }
        if tok.is("false") {
            self.i += 1;
            return Ok(E::Const { v: CVal::Bool(false), ty: OT_BOOL, line });
        }
        if tok.is("null") {
            self.i += 1;
            return Ok(E::Const { v: CVal::Null, ty: OT_NULL, line });
        }
        if tok.is("this") {
            self.i += 1;
            return Ok(E::Name { name: "this".into(), line });
        }
        if tok.is("vargc") {
            self.i += 1;
            return Ok(E::Vargc { line });
        }
        if tok.is("vargv") {
            self.i += 1;
            self.expect("[")?;
            let index = self.parse_expr()?;
            self.expect("]")?;
            return Ok(E::Vargv { index: Box::new(index), line });
        }
        if tok.is("::") && tok.kind == Kind::Op {
            self.i += 1;
            if self.tok().kind == Kind::Id {
                let key = self.expect_id()?;
                return Ok(E::Member {
                    obj: Box::new(E::Root { line }),
                    key: Box::new(E::str_const(key.s().to_string(), key.line)),
                    computed: false,
                    line,
                });
            }
            return Ok(E::Root { line });
        }
        if tok.is("function") {
            let f = self.parse_function(false)?;
            return Ok(E::Closure { func: Box::new(f), line });
        }
        if tok.is("{") && tok.kind == Kind::Op {
            return self.parse_table();
        }
        if tok.is("[") && tok.kind == Kind::Op {
            return self.parse_array();
        }
        if tok.is("(") {
            self.i += 1;
            let e = self.parse_expr()?;
            self.expect(")")?;
            return Ok(e);
        }
        if tok.kind == Kind::Id {
            self.i += 1;
            return Ok(E::Name { name: tok.s().to_string(), line });
        }
        Err(BuildError::new(format!("unexpected {} in an expression", tok.repr()), line))
    }

    fn parse_table(&mut self) -> B<E> {
        let line = self.expect("{")?.line;
        let mut entries = vec![];
        while !self.at("}") && !self.eof() {
            if self.at("function") {
                let f = self.parse_function(false)?;
                let key = f.name.clone().map(|n| E::str_const(n, f.line));
                let fl = f.line;
                entries.push((key, E::Closure { func: Box::new(f), line: fl }));
            } else if self.accept("[") {
                let key = self.parse_expr()?;
                self.expect("]")?;
                self.expect("=")?;
                let v = self.parse_expr()?;
                entries.push((Some(key), v));
            } else {
                let key = self.expect_id()?;
                self.expect("=")?;
                let v = self.parse_expr()?;
                entries.push((Some(E::str_const(key.s().to_string(), key.line)), v));
            }
            // a comma is optional everywhere (the decompiler writes none after a function entry)
            self.accept(",");
        }
        self.expect("}")?;
        Ok(E::Table { entries, line })
    }

    fn parse_array(&mut self) -> B<E> {
        let line = self.expect("[")?.line;
        let mut items = vec![];
        while !self.at("]") && !self.eof() {
            items.push(self.parse_expr()?);
            if !self.accept(",") {
                break;
            }
        }
        self.expect("]")?;
        Ok(E::Array { items, line })
    }

    fn parse_function(&mut self, require_name: bool) -> B<FuncNode> {
        let line = self.expect("function")?.line;
        let mut name = None;
        if matches!(self.tok().kind, Kind::Id | Kind::Kw) && self.peek(1).is("(") {
            name = Some(self.tok().s().to_string());
            self.i += 1;
        } else if require_name {
            return Err(BuildError::new("expected a function name", line));
        }
        self.expect("(")?;
        let mut params = vec![];
        let mut varparams = false;
        while !self.at(")") {
            if self.accept("...") {
                varparams = true;
                break;
            }
            params.push(self.expect_id()?.s().to_string());
            if !self.accept(",") {
                break;
            }
        }
        self.expect(")")?;
        let body = self.parse_block()?;
        Ok(FuncNode { uid: self.next_uid(), name, params, varparams, body, line })
    }
}

/// `parse_source`: the module function of a readable `.nut`.
pub fn parse_source(text: &str) -> B<FuncNode> {
    let toks = lex(text)?;
    Parser { toks, i: 0, uid: 0 }.parse_module()
}

// ---------------------------------------------------------------------------------------------- closures in emission order

fn expr_closures<'a>(e: &'a E, out: &mut Vec<&'a FuncNode>) {
    match e {
        E::Closure { func, .. } => out.push(func),
        E::Const { .. } | E::Name { .. } | E::Root { .. } | E::Vargc { .. } => {}
        E::Member { obj, key, computed, .. } => {
            expr_closures(obj, out);
            if *computed {
                expr_closures(key, out);
            }
        }
        E::Call { callee, args, .. } => {
            expr_closures(callee, out);
            args.iter().for_each(|a| expr_closures(a, out));
        }
        E::Unary { e, .. } | E::Postfix { e, .. } => expr_closures(e, out),
        E::Bin { l, r, .. } => {
            expr_closures(l, out);
            expr_closures(r, out);
        }
        E::Tern { c, t, o, .. } => {
            expr_closures(c, out);
            expr_closures(t, out);
            expr_closures(o, out);
        }
        E::Assign { target, value, .. } => {
            expr_closures(target, out);
            expr_closures(value, out);
        }
        E::Table { entries, .. } => {
            for (k, v) in entries {
                if let Some(k) = k {
                    expr_closures(k, out);
                }
                expr_closures(v, out);
            }
        }
        E::Array { items, .. } => items.iter().for_each(|i| expr_closures(i, out)),
        E::Delegate { parent, table, .. } => {
            expr_closures(parent, out);
            expr_closures(table, out);
        }
        E::Vargv { index, .. } => expr_closures(index, out),
    }
}

fn stmt_closures<'a>(s: &'a S, out: &mut Vec<&'a FuncNode>) {
    match s {
        S::Expr { e, .. } | S::Assign { a: e, .. } | S::Delegate { e, .. } => expr_closures(e, out),
        S::Local { init, .. } => {
            if let Some(i) = init {
                expr_closures(i, out);
            }
        }
        S::If { cond, then, other, .. } => {
            expr_closures(cond, out);
            then.iter().for_each(|x| stmt_closures(x, out));
            other.iter().for_each(|x| stmt_closures(x, out));
        }
        S::While { cond, body, .. } => {
            if let Some(c) = cond {
                expr_closures(c, out);
            }
            body.iter().for_each(|x| stmt_closures(x, out));
        }
        S::For { init, cond, incr, body, .. } => {
            if let Some(i) = init {
                stmt_closures(i, out);
            }
            if let Some(c) = cond {
                expr_closures(c, out);
            }
            if let Some(i) = incr {
                stmt_closures(i, out);
            }
            body.iter().for_each(|x| stmt_closures(x, out));
        }
        S::Switch { subject, arms, .. } => {
            expr_closures(subject, out);
            for (v, body) in arms {
                if let Some(v) = v {
                    expr_closures(v, out);
                }
                body.iter().for_each(|x| stmt_closures(x, out));
            }
        }
        S::Return { value, .. } => {
            if let Some(v) = value {
                expr_closures(v, out);
            }
        }
        S::FuncDecl { func, .. } => out.push(func),
        S::Break { .. } | S::Continue { .. } => {}
    }
}

pub fn direct_closures(f: &FuncNode) -> Vec<&FuncNode> {
    let mut out = vec![];
    f.body.iter().for_each(|s| stmt_closures(s, &mut out));
    out
}

// ---------------------------------------------------------------------------------------------- code generator

fn cmp_code(op: &str) -> Option<i64> {
    Some(match op {
        ">" => 0,
        ">=" => 2,
        "<" => 3,
        "<=" => 4,
        _ => return None,
    })
}

fn bw_code(op: &str) -> Option<i64> {
    Some(match op {
        "&" => 0,
        "|" => 2,
        "^" => 3,
        "<<" => 4,
        ">>" => 5,
        ">>>" => 6,
        _ => return None,
    })
}

fn is_arith(op: &str) -> bool {
    matches!(op, "+" | "-" | "*" | "/" | "%")
}

/// `struct.pack("<f", x)`: f32 rounding, OverflowError for finite values beyond the f32 range.
fn pack_f32(x: f64) -> B<f32> {
    let f = x as f32;
    if x.is_finite() && f.is_infinite() {
        return Err(BuildError::other("OverflowError", "float too large to pack with f format"));
    }
    Ok(f)
}

struct Local {
    name: String,
    slot: i64,
    start: i64,
    end: i64,
}

struct Gen<'a> {
    func: &'a FuncNode,
    children: Vec<Func>,
    name: Option<String>,
    sourcename: Obj,
    params: Vec<String>,
    nparams: i64,
    varparams: u8,
    ins: Vec<Insn>,
    lits: Vec<Obj>,
    lit_map: HashMap<String, usize>,
    locals: Vec<Local>,
    lineinfos: Vec<(i64, i64)>,
    top: i64,
    max_top: i64,
    local_top: i64,
    scopes: Vec<(i64, i64)>,
    breaks: Vec<Vec<usize>>,
    continues: Vec<(Vec<usize>, i64)>,
    line: i64,
    last_line: i64,
    closure_idx: HashMap<usize, usize>,
}

impl<'a> Gen<'a> {
    fn new(func: &'a FuncNode, children: Vec<Func>, name: Option<String>, sourcename: Obj) -> Gen<'a> {
        let mut params = vec!["this".to_string()];
        params.extend(func.params.iter().cloned());
        let nparams = params.len() as i64;
        let locals = params.iter().enumerate().map(|(i, p)| Local { name: p.clone(), slot: i as i64, start: 0, end: -1 }).collect();
        Gen {
            func,
            children,
            name,
            sourcename,
            params,
            nparams,
            varparams: func.varparams as u8,
            ins: vec![],
            lits: vec![],
            lit_map: HashMap::new(),
            locals,
            lineinfos: vec![],
            top: nparams,
            max_top: nparams,
            local_top: nparams,
            scopes: vec![],
            breaks: vec![],
            continues: vec![],
            line: if func.line != 0 { func.line } else { 1 },
            last_line: 0,
            closure_idx: HashMap::new(),
        }
    }

    // -- low level
    fn emit(&mut self, opname: &str, a0: i64, a1: i64, a2: i64, a3: i64) -> usize {
        let pc = self.ins.len();
        self.ins.push(Insn { op: op(opname), arg0: (a0 & 0xFF) as u8, arg1: a1 as i32, arg2: (a2 & 0xFF) as u8, arg3: (a3 & 0xFF) as u8 });
        if self.line != self.last_line {
            self.lineinfos.push((self.line, pc as i64));
            self.last_line = self.line;
        }
        pc
    }

    fn patch(&mut self, pc: usize, target: Option<usize>) {
        let target = target.unwrap_or(self.ins.len()) as i64;
        self.ins[pc].arg1 = (target - (pc as i64 + 1)) as i32;
    }

    fn alloc(&mut self, count: i64) -> B<i64> {
        let base = self.top;
        self.top += count;
        if self.top > MAX_STACK {
            return Err(BuildError::new(
                format!("function needs {} VM registers; the Squirrel VM allows {MAX_STACK}", self.top),
                self.line,
            ));
        }
        self.max_top = self.max_top.max(self.top);
        Ok(base)
    }

    fn string_lit(&mut self, value: &str) -> i64 {
        if let Some(&i) = self.lit_map.get(value) {
            return i as i64;
        }
        let index = self.lits.len();
        self.lits.push(Obj { ty: OT_STRING, val: Val::Str(value.to_string()) });
        self.lit_map.insert(value.to_string(), index);
        index as i64
    }

    // -- scopes and locals
    fn push_scope(&mut self) {
        self.scopes.push((self.local_top, self.top));
    }

    fn pop_scope(&mut self) {
        let (saved_local, saved_top) = self.scopes.pop().expect("scope");
        let end = (self.ins.len() as i64 - 1).max(0);
        let function_scope = self.scopes.is_empty();
        for info in &mut self.locals {
            if info.end == -1 && info.slot >= saved_local {
                // a local declared as the last statement of a block gets start > end, like Squirrel's compiler;
                // function-scope locals are closed after the implicit RETURN (compile())
                info.end = if function_scope { -1 } else { end };
            }
        }
        self.local_top = saved_local;
        self.top = saved_top.min(self.local_top);
    }

    fn declare_local(&mut self, name: &str) -> B<i64> {
        let slot = self.local_top;
        self.local_top += 1;
        self.top = self.top.max(self.local_top);
        self.max_top = self.max_top.max(self.top);
        if self.local_top > MAX_STACK {
            return Err(BuildError::new(format!("too many live locals (slot {})", self.local_top), self.line));
        }
        // start is patched to the pc *after* the initializer (the decompiler's `local x = <expr>` convention)
        self.locals.push(Local { name: name.to_string(), slot, start: -1, end: -1 });
        Ok(slot)
    }

    fn lookup(&self, name: &str) -> Option<i64> {
        self.locals.iter().rev().find(|l| l.name == name && l.end == -1).map(|l| l.slot)
    }

    fn dst_or_alloc(&mut self, dst: Option<i64>) -> B<i64> {
        match dst {
            Some(d) => Ok(d),
            None => self.alloc(1),
        }
    }

    // -- expressions
    fn expr(&mut self, e: &E, dst: Option<i64>) -> B<i64> {
        match e {
            E::Const { .. } => self.gen_const(e, dst),
            E::Name { name, .. } => {
                let slot = if name == "this" {
                    0
                } else {
                    match self.lookup(name) {
                        Some(s) => s,
                        None => {
                            let slot = self.dst_or_alloc(dst)?;
                            let idx = self.string_lit(name);
                            self.emit("GETK", slot, idx, 0, 0);
                            return Ok(slot);
                        }
                    }
                };
                if let Some(d) = dst
                    && d != slot {
                        self.emit("MOVE", d, slot, 0, 0);
                        return Ok(d);
                    }
                Ok(slot)
            }
            E::Root { .. } => {
                let d = self.dst_or_alloc(dst)?;
                self.emit("LOADROOTTABLE", d, 0, 0, 0);
                Ok(d)
            }
            E::Member { obj, key, computed, .. } => {
                let o = self.expr(obj, None)?;
                let d = self.dst_or_alloc(dst)?;
                if *computed {
                    let k = self.expr(key, None)?;
                    self.emit("GET", d, o, k, 0);
                } else {
                    let name = key_name(key)?;
                    let idx = self.string_lit(&name);
                    self.emit("GETK", d, idx, o, 0);
                }
                Ok(d)
            }
            E::Call { .. } => self.gen_call(e, true, dst),
            E::Unary { .. } => self.gen_unary(e, dst),
            E::Postfix { op, e, .. } => self.gen_incdec(e, op, true, dst),
            E::Bin { .. } => self.gen_bin(e, dst),
            E::Tern { c, t, o, .. } => {
                let d = self.dst_or_alloc(dst)?;
                let cond = self.expr(c, None)?;
                let jz = self.emit("JZ", cond, 0, 0, 0);
                self.gen_into(t, d)?;
                let jmp = self.emit("JMP", 0, 0, 0, 0);
                self.patch(jz, None);
                self.gen_into(o, d)?;
                self.patch(jmp, None);
                Ok(d)
            }
            E::Assign { .. } => self.gen_assign(e, dst),
            E::Table { entries, line } => {
                let d = self.dst_or_alloc(dst)?;
                self.emit("NEWTABLE", d, entries.len() as i64, 0, 0);
                for (k, v) in entries {
                    let Some(k) = k else { return Err(BuildError::new("table entry without a key", *line)) };
                    let kr = self.expr(k, None)?;
                    let vr = self.expr(v, None)?;
                    self.emit("NEWSLOTA", 0, d, kr, vr);
                    // per-entry key / value registers die immediately
                    self.top = self.local_top.max(d + 1);
                }
                Ok(d)
            }
            E::Array { items, .. } => {
                let d = self.dst_or_alloc(dst)?;
                self.emit("NEWARRAY", d, items.len() as i64, 0, 0);
                for item in items {
                    let v = self.expr(item, None)?;
                    self.emit("APPENDARRAY", d, v, 0, 0);
                    self.top = self.local_top.max(d + 1);
                }
                Ok(d)
            }
            E::Closure { func, .. } => self.gen_closure(func.uid, dst),
            E::Delegate { parent, table, .. } => {
                let p = self.expr(parent, None)?;
                let t = self.expr(table, None)?;
                let d = dst.unwrap_or(p);
                self.emit("DELEGATE", d, t, p, 0);
                Ok(d)
            }
            E::Vargc { .. } => {
                let d = self.dst_or_alloc(dst)?;
                self.emit("VARGC", d, 0, 0, 0);
                Ok(d)
            }
            E::Vargv { index, .. } => {
                let i = self.expr(index, None)?;
                let d = self.dst_or_alloc(dst)?;
                self.emit("GETVARGV", d, i, 0, 0);
                Ok(d)
            }
        }
    }

    fn gen_into(&mut self, e: &E, target: i64) -> B<i64> {
        let reg = self.expr(e, Some(target))?;
        if reg != target {
            self.emit("MOVE", target, reg, 0, 0);
        }
        Ok(target)
    }

    fn gen_const(&mut self, e: &E, dst: Option<i64>) -> B<i64> {
        let E::Const { v, ty, .. } = e else { unreachable!() };
        let d = self.dst_or_alloc(dst)?;
        match *ty {
            OT_INTEGER => {
                let value = match v {
                    CVal::Int(i) => *i,
                    CVal::Bool(b) => *b as i128,
                    CVal::Float(f) => f.trunc() as i128,
                    _ => 0,
                };
                if !(-(1i128 << 31)..(1i128 << 31)).contains(&value) {
                    // a LOAD of an out-of-range integer literal: sqbin.build cannot pack it
                    return Err(BuildError::other("error", "'i' format requires -2147483648 <= number <= 2147483647"));
                }
                self.emit("LOADINT", d, 0, 0, 0);
                self.ins.last_mut().unwrap().arg1 = value as i32;
            }
            OT_FLOAT => {
                let f = match v {
                    CVal::Float(f) => *f,
                    CVal::Int(i) => *i as f64,
                    _ => 0.0,
                };
                let raw = pack_f32(f)?.to_bits() as i32;
                self.emit("LOADFLOAT", d, raw as i64, 0, 0);
            }
            OT_BOOL => {
                let b = matches!(v, CVal::Bool(true));
                self.emit("LOADBOOL", d, b as i64, 0, 0);
            }
            OT_STRING => {
                let s = match v {
                    CVal::Str(s) => s.clone(),
                    _ => String::new(),
                };
                let idx = self.string_lit(&s);
                self.emit("LOAD", d, idx, 0, 0);
            }
            _ => {
                self.emit("LOADNULLS", d, 1, 0, 0);
            }
        }
        Ok(d)
    }

    fn call_tail(&mut self, fn_reg: i64, this: i64, nargs: usize, want_value: bool, dst: Option<i64>) -> i64 {
        // The game's VM loads the CALL target byte unsigned: a discarded result goes to the lowest free
        // temporary (`local_top`) instead of stock Squirrel's -1 (see the Python source for the crash story).
        let target = if want_value { fn_reg } else { self.local_top };
        self.emit("CALL", target, fn_reg, this, nargs as i64 + 1);
        let out = if want_value { self.finish(dst, fn_reg) } else { fn_reg };
        self.top = self.local_top.max(fn_reg + 1);
        out
    }

    fn gen_call(&mut self, e: &E, want_value: bool, dst: Option<i64>) -> B<i64> {
        let E::Call { callee, args, .. } = e else { unreachable!() };
        if let E::Member { obj, key, computed, .. } = callee.as_ref() {
            let o = self.expr(obj, None)?;
            let mut key_reg = 0;
            let mut key_lit = 0;
            if *computed {
                key_reg = self.expr(key, None)?;
            } else {
                let name = key_name(key)?;
                key_lit = self.string_lit(&name);
            }
            let base = self.alloc(2 + args.len() as i64)?;
            let (f, this) = (base, base + 1);
            if *computed {
                self.emit("PREPCALL", f, key_reg, o, this);
            } else {
                self.emit("PREPCALLK", f, key_lit, o, this);
            }
            for (i, a) in args.iter().enumerate() {
                self.gen_into(a, base + 2 + i as i64)?;
            }
            return Ok(self.call_tail(f, this, args.len(), want_value, dst));
        }
        // a bare `f(...)` is a lookup on the script table (`this`): PREPCALLK with obj = this
        if let E::Name { name, .. } = callee.as_ref()
            && name != "this" && self.lookup(name).is_none() {
                let key_lit = self.string_lit(name);
                let base = self.alloc(2 + args.len() as i64)?;
                let (f, this) = (base, base + 1);
                self.emit("PREPCALLK", f, key_lit, 0, this);
                for (i, a) in args.iter().enumerate() {
                    self.gen_into(a, base + 2 + i as i64)?;
                }
                return Ok(self.call_tail(f, this, args.len(), want_value, dst));
            }
        let f = self.expr(callee, None)?;
        let base = self.alloc(1 + args.len() as i64)?;
        let this = base;
        // a call through a local closure still passes the current `this` (a MOVE, like the game's compiler)
        self.emit("MOVE", this, 0, 0, 0);
        for (i, a) in args.iter().enumerate() {
            self.gen_into(a, base + 1 + i as i64)?;
        }
        Ok(self.call_tail(f, this, args.len(), want_value, dst))
    }

    fn finish(&mut self, dst: Option<i64>, reg: i64) -> i64 {
        if let Some(d) = dst
            && d != reg {
                self.emit("MOVE", d, reg, 0, 0);
                return d;
            }
        reg
    }

    fn gen_unary(&mut self, e: &E, dst: Option<i64>) -> B<i64> {
        let E::Unary { op: o, e: inner, line } = e else { unreachable!() };
        if o == "++" || o == "--" {
            return self.gen_incdec(inner, o, false, dst);
        }
        if o == "delete" {
            let E::Member { obj, key, computed, .. } = inner.as_ref() else {
                return Err(BuildError::new("delete needs a table slot", *line));
            };
            let ob = self.expr(obj, None)?;
            let out = self.dst_or_alloc(dst)?;
            if *computed {
                let k = self.expr(key, None)?;
                self.emit("DELETE", out, ob, k, 0);
            } else {
                let name = key_name(key)?;
                let idx = self.string_lit(&name);
                let k = self.alloc(1)?;
                self.emit("LOAD", k, idx, 0, 0);
                self.emit("DELETE", out, ob, k, 0);
            }
            return Ok(out);
        }
        if o == "+" {
            return self.expr(inner, dst);
        }
        let src = self.expr(inner, None)?;
        let out = self.dst_or_alloc(dst)?;
        let name = match o.as_str() {
            "-" => "NEG",
            "!" => "NOT",
            "~" => "BWNOT",
            "typeof" => "TYPEOF",
            "clone" => "CLONE",
            _ => return Err(BuildError::new(format!("unsupported unary operator {}", str_repr(o)), *line)),
        };
        self.emit(name, out, src, 0, 0);
        Ok(out)
    }

    fn gen_incdec(&mut self, target: &E, o: &str, post: bool, dst: Option<i64>) -> B<i64> {
        let delta: i64 = if o == "++" { 1 } else { -1 };
        if let E::Name { name, line } = target {
            let slot = if name == "this" { Some(0) } else { self.lookup(name) };
            let Some(slot) = slot else {
                return Err(BuildError::new(format!("{o}{name}: only local variables can be incremented"), *line));
            };
            let out = self.dst_or_alloc(dst)?;
            self.emit(if post { "PINCL" } else { "INCL" }, out, slot, 0, delta & 0xFF);
            return Ok(out);
        }
        Err(BuildError::new(format!("{o} is only supported on local variables (decompiler output always is)"), target.line()))
    }

    fn gen_bin(&mut self, e: &E, dst: Option<i64>) -> B<i64> {
        let E::Bin { op: o, l, r, line } = e else { unreachable!() };
        if o == "&&" || o == "||" {
            let out = self.dst_or_alloc(dst)?;
            self.gen_into(l, out)?;
            let pc = self.emit(if o == "&&" { "AND" } else { "OR" }, out, 0, out, 0);
            self.gen_into(r, out)?;
            self.patch(pc, None);
            return Ok(out);
        }
        let left = self.expr(l, None)?;
        let right = self.expr(r, None)?;
        let d = self.dst_or_alloc(dst)?;
        if o == "==" || o == "!=" {
            self.emit(if o == "==" { "EQ" } else { "NE" }, d, right, left, 0);
        } else if let Some(c) = cmp_code(o) {
            self.emit("CMP", d, right, left, c);
        } else if let Some(c) = bw_code(o) {
            self.emit("BITW", d, right, left, c);
        } else if is_arith(o) {
            self.emit("ARITH", d, right, left, o.as_bytes()[0] as i64);
        } else if o == "in" {
            self.emit("EXISTS", d, left, right, 0);
        } else if o == "instanceof" {
            self.emit("INSTANCEOF", d, left, right, 0);
        } else {
            return Err(BuildError::new(format!("unsupported binary operator {}", str_repr(o)), *line));
        }
        Ok(d)
    }

    fn gen_assign(&mut self, e: &E, dst: Option<i64>) -> B<i64> {
        let E::Assign { target, op: o, value, line } = e else { unreachable!() };
        let o = o.as_str();
        match target.as_ref() {
            E::Name { name, .. } if name != "this" => {
                let slot = self.lookup(name);
                if let Some(slot) = slot
                    && o != "<-" {
                        if o == "=" {
                            self.gen_into(value, slot)?;
                            return Ok(self.finish(dst, slot));
                        }
                        // local x += v  ->  COMPARITHL dst, slot, v, operator
                        let v = self.expr(value, None)?;
                        let out = self.dst_or_alloc(dst)?;
                        self.emit("COMPARITHL", out, slot, v, o.as_bytes()[0] as i64);
                        return Ok(out);
                    }
                if o == "<-" {
                    return self.gen_newslot(name, value, dst);
                }
                // global: this.name = value
                let key = self.alloc(1)?;
                let idx = self.string_lit(name);
                self.emit("LOAD", key, idx, 0, 0);
                if o == "=" {
                    let v = self.expr(value, None)?;
                    let out = self.dst_or_alloc(dst)?;
                    self.emit("SET", out, 0, key, v);
                    return Ok(out);
                }
                let read = self.alloc(1)?;
                self.emit("GETK", read, idx, 0, 0);
                let rhs = self.expr(value, None)?;
                let comb = self.alloc(1)?;
                self.emit_compound(comb, read, rhs, o)?;
                let out = self.dst_or_alloc(dst)?;
                self.emit("SET", out, 0, key, comb);
                Ok(out)
            }
            E::Member { obj, key, computed, .. } => {
                let ob = self.expr(obj, None)?;
                let k = if *computed {
                    self.expr(key, None)?
                } else {
                    let name = key_name(key)?;
                    let idx = self.string_lit(&name);
                    let k = self.alloc(1)?;
                    self.emit("LOAD", k, idx, 0, 0);
                    k
                };
                if o == "=" || o == "<-" {
                    let v = self.expr(value, None)?;
                    let out = self.dst_or_alloc(dst)?;
                    self.emit(if o == "<-" { "NEWSLOT" } else { "SET" }, out, ob, k, v);
                    return Ok(out);
                }
                let read = self.alloc(1)?;
                self.emit("GET", read, ob, k, 0);
                let rhs = self.expr(value, None)?;
                let comb = self.alloc(1)?;
                self.emit_compound(comb, read, rhs, o)?;
                let out = self.dst_or_alloc(dst)?;
                self.emit("SET", out, ob, k, comb);
                Ok(out)
            }
            E::Root { .. } => Err(BuildError::new("cannot assign to ::", *line)),
            _ => Err(BuildError::new("unsupported assignment target", *line)),
        }
    }

    fn emit_compound(&mut self, d: i64, left: i64, right: i64, o: &str) -> B<()> {
        let mut chars: Vec<char> = o.chars().collect();
        chars.pop();
        let base: String = chars.into_iter().collect();
        if base == "==" || base == "!=" || cmp_code(&base).is_some() {
            return Err(BuildError::new(format!("{o} is not assignable"), self.line));
        }
        if let Some(c) = bw_code(&base) {
            self.emit("BITW", d, right, left, c);
        } else if is_arith(&base) {
            self.emit("ARITH", d, right, left, base.as_bytes()[0] as i64);
        } else {
            return Err(BuildError::new(format!("unsupported compound operator {}", str_repr(o)), self.line));
        }
        Ok(())
    }

    fn gen_newslot(&mut self, name: &str, value: &E, dst: Option<i64>) -> B<i64> {
        let key = self.alloc(1)?;
        let idx = self.string_lit(name);
        self.emit("LOAD", key, idx, 0, 0);
        let v = self.expr(value, None)?;
        let out = self.dst_or_alloc(dst)?;
        self.emit("NEWSLOT", out, 0, key, v);
        Ok(out)
    }

    fn gen_closure(&mut self, uid: usize, dst: Option<i64>) -> B<i64> {
        // index among this function's direct children, in direct_closures() order
        let index = *self.closure_idx.get(&uid).ok_or_else(|| BuildError::other("KeyError", uid.to_string()))?;
        let d = self.dst_or_alloc(dst)?;
        self.emit("CLOSURE", d, index as i64, 0, 0);
        Ok(d)
    }

    // -- statements
    fn gen_stmt(&mut self, s: &S) -> B<()> {
        if s.line() != 0 {
            self.line = s.line();
        }
        self.gen_stmt_inner(s)?;
        // every temporary dies at the end of its statement; only locals survive
        self.top = self.local_top;
        Ok(())
    }

    fn gen_body(&mut self, body: &[S]) -> B<()> {
        self.push_scope();
        for x in body {
            self.gen_stmt(x)?;
        }
        self.pop_scope();
        Ok(())
    }

    fn patch_breaks(&mut self, end: usize) {
        let pcs = std::mem::take(self.breaks.last_mut().unwrap());
        for pc in pcs {
            self.patch(pc, Some(end));
        }
    }

    fn gen_stmt_inner(&mut self, s: &S) -> B<()> {
        match s {
            S::Expr { e, .. } => match e {
                E::Call { .. } => {
                    self.gen_call(e, false, None)?;
                }
                E::Assign { .. } => {
                    self.gen_assign(e, None)?;
                }
                _ => {
                    self.expr(e, None)?;
                }
            },
            S::Local { name, init, .. } => {
                let slot = self.declare_local(name)?;
                match init {
                    None => {
                        self.emit("LOADNULLS", slot, 1, 0, 0);
                    }
                    Some(i) => {
                        self.gen_into(i, slot)?;
                    }
                }
                let n = self.ins.len() as i64;
                if let Some(info) = self.locals.iter_mut().rev().find(|l| l.slot == slot && l.start == -1) {
                    info.start = n;
                }
            }
            S::Assign { a, .. } => {
                self.gen_assign(a, None)?;
            }
            S::If { cond, then, other, .. } => {
                let c = self.expr(cond, None)?;
                let jz = self.emit("JZ", c, 0, 0, 0);
                self.gen_body(then)?;
                if !other.is_empty() {
                    let jmp = self.emit("JMP", 0, 0, 0, 0);
                    self.patch(jz, None);
                    self.gen_body(other)?;
                    self.patch(jmp, None);
                } else {
                    self.patch(jz, None);
                }
            }
            S::While { cond, body, .. } => {
                let start = self.ins.len();
                let jz = match cond {
                    Some(c) => {
                        let r = self.expr(c, None)?;
                        Some(self.emit("JZ", r, 0, 0, 0))
                    }
                    None => None,
                };
                self.breaks.push(vec![]);
                self.continues.push((vec![], start as i64));
                self.gen_body(body)?;
                self.emit("JMP", 0, 0, 0, 0);
                let last = self.ins.len() - 1;
                self.patch(last, Some(start));
                let end = self.ins.len();
                if let Some(jz) = jz {
                    self.patch(jz, Some(end));
                }
                self.patch_breaks(end);
                let (pcs, _) = self.continues.pop().unwrap();
                for pc in pcs {
                    self.patch(pc, Some(start));
                }
                self.breaks.pop();
            }
            S::For { init, cond, incr, body, .. } => {
                self.push_scope();
                if let Some(i) = init {
                    self.gen_stmt(i)?;
                }
                let start = self.ins.len();
                let jz = match cond {
                    Some(c) => {
                        let r = self.expr(c, None)?;
                        Some(self.emit("JZ", r, 0, 0, 0))
                    }
                    None => None,
                };
                self.breaks.push(vec![]);
                self.continues.push((vec![], -1));
                self.gen_body(body)?;
                let incr_start = self.ins.len();
                if let Some(i) = incr {
                    self.gen_stmt(i)?;
                }
                self.emit("JMP", 0, 0, 0, 0);
                let last = self.ins.len() - 1;
                self.patch(last, Some(start));
                let end = self.ins.len();
                if let Some(jz) = jz {
                    self.patch(jz, Some(end));
                }
                self.patch_breaks(end);
                let (pcs, _) = self.continues.pop().unwrap();
                for pc in pcs {
                    self.patch(pc, Some(incr_start));
                }
                self.breaks.pop();
                self.pop_scope();
            }
            S::Switch { subject, arms, .. } => {
                // the subject survives every case body: a pseudo-local, not a temporary
                let subject_slot = self.local_top;
                self.local_top += 1;
                self.top = self.top.max(self.local_top);
                let r = self.gen_switch(subject, arms, subject_slot);
                self.local_top = subject_slot;
                self.top = self.top.min(subject_slot);
                r?;
            }
            S::Return { value, .. } => match value {
                None => {
                    self.emit("RETURN", 0xFF, 0, 0, 0);
                }
                Some(v) => {
                    let r = self.expr(v, None)?;
                    self.emit("RETURN", 1, r, 0, 0);
                }
            },
            S::Break { line } => {
                if self.breaks.is_empty() {
                    return Err(BuildError::new("break outside a loop or switch", *line));
                }
                let pc = self.emit("JMP", 0, 0, 0, 0);
                self.breaks.last_mut().unwrap().push(pc);
            }
            S::Continue { line } => {
                if self.continues.is_empty() {
                    return Err(BuildError::new("continue outside a loop", *line));
                }
                let pc = self.emit("JMP", 0, 0, 0, 0);
                self.continues.last_mut().unwrap().0.push(pc);
            }
            S::FuncDecl { func, .. } => {
                let key = self.alloc(1)?;
                let idx = self.string_lit(func.name.as_deref().unwrap_or(""));
                self.emit("LOAD", key, idx, 0, 0);
                let closure = self.gen_closure(func.uid, None)?;
                let d = self.alloc(1)?;
                self.emit("NEWSLOT", d, 0, key, closure);
            }
            S::Delegate { e, .. } => {
                self.expr(e, None)?;
            }
        }
        Ok(())
    }

    fn gen_switch(&mut self, subject: &E, arms: &[(Option<E>, Vec<S>)], subject_slot: i64) -> B<()> {
        self.gen_into(subject, subject_slot)?;
        self.breaks.push(vec![]);
        for (value, body) in arms {
            let Some(value) = value else {
                self.gen_body(body)?;
                continue;
            };
            let reg = self.expr(value, None)?;
            self.emit("EQ", reg, reg, subject_slot, 0);
            let jz = self.emit("JZ", reg, 0, 0, 0);
            self.gen_body(body)?;
            self.patch(jz, None);
            let jmp = self.emit("JMP", 0, 0, 0, 0);
            self.breaks.last_mut().unwrap().push(jmp);
        }
        let end = self.ins.len();
        let pcs = self.breaks.pop().unwrap();
        for pc in pcs {
            self.patch(pc, Some(end));
        }
        Ok(())
    }

    // -- driver
    fn compile(mut self) -> B<Func> {
        let kids = direct_closures(self.func);
        self.closure_idx = kids.iter().enumerate().map(|(i, k)| (k.uid, i)).collect();
        if kids.len() != self.children.len() {
            return Err(BuildError::new(format!("{} closures found but {} compiled", kids.len(), self.children.len()), self.func.line));
        }
        self.push_scope();
        let func = self.func;
        for s in &func.body {
            self.gen_stmt(s)?;
        }
        self.pop_scope();
        self.emit("RETURN", 0xFF, 0, 0, 0);
        let last = self.ins.len() as i64 - 1;
        for info in &mut self.locals {
            if info.end == -1 {
                info.end = last;
            }
        }
        let u = |v: i64| -> B<u32> { u32::try_from(v).map_err(|_| BuildError::other("error", "'I' format requires 0 <= number <= 4294967295")) };
        let mut localvarinfos = vec![];
        for l in &self.locals {
            localvarinfos.push((Obj { ty: OT_STRING, val: Val::Str(l.name.clone()) }, u(l.slot)?, u(l.start)?, u(l.end)?));
        }
        let mut lineinfos = vec![];
        for &(l, pc) in &self.lineinfos {
            lineinfos.push((u(l)?, u(pc)?));
        }
        let name = match &self.name {
            Some(n) if !n.is_empty() => Obj { ty: OT_STRING, val: Val::Str(n.clone()) },
            _ => Obj { ty: OT_NULL, val: Val::Null },
        };
        Ok(Func {
            sourcename: self.sourcename,
            name,
            literals: self.lits,
            parameters: self.params.iter().map(|p| Obj { ty: OT_STRING, val: Val::Str(p.clone()) }).collect(),
            outervalues: vec![],
            localvarinfos,
            lineinfos,
            defaultparams: vec![],
            instructions: self.ins,
            functions: self.children,
            stacksize: self.max_top.max(self.nparams) as u32,
            bgenerator: 0,
            varparams: self.varparams,
        })
    }
}

fn key_name(key: &E) -> B<String> {
    if let E::Const { v: CVal::Str(s), ty: OT_STRING, .. } = key {
        return Ok(s.clone());
    }
    Err(BuildError::new("a non-literal member name must use [ ]", key.line()))
}

// ---------------------------------------------------------------------------------------------- validation

enum Operand {
    R(usize),
    N(usize, usize),
}

fn register_operands(name: &str) -> &'static [Operand] {
    use Operand::{N, R};
    match name {
        "LOAD" | "LOADINT" | "LOADFLOAT" | "LOADBOOL" => &[R(0)],
        "DLOAD" => &[R(0), R(2)],
        "TAILCALL" | "CALL" => &[R(0), R(1), N(2, 3)],
        "PREPCALL" => &[R(0), R(1), R(2), R(3)],
        "PREPCALLK" => &[R(0), R(2), R(3)],
        "GETK" => &[R(0), R(2)],
        "MOVE" => &[R(0), R(1)],
        "NEWSLOT" => &[R(0), R(1), R(2), R(3)],
        "NEWSLOTA" => &[R(1), R(2), R(3)],
        "DELETE" => &[R(0), R(1), R(2)],
        "SET" => &[R(0), R(1), R(2), R(3)],
        "GET" | "EQ" | "NE" | "ARITH" | "BITW" | "CMP" => &[R(0), R(1), R(2)],
        "RETURN" => &[R(1)],
        "LOADNULLS" | "LOADROOTTABLE" | "JNZ" | "JZ" | "LOADFREEVAR" | "VARGC" => &[R(0)],
        "GETVARGV" => &[R(0), R(1)],
        "NEWTABLE" | "NEWARRAY" => &[R(0)],
        "APPENDARRAY" | "GETPARENT" => &[R(0), R(1)],
        "COMPARITH" => &[R(0), R(1), R(2)],
        "COMPARITHL" => &[R(0), R(2)],
        "INC" => &[R(0), R(1)],
        "INCL" => &[R(0)],
        "PINC" => &[R(0), R(1)],
        "PINCL" => &[R(0)],
        "EXISTS" | "INSTANCEOF" => &[R(0), R(1), R(2)],
        "AND" | "OR" => &[R(0), R(2)],
        "NEG" | "NOT" | "BWNOT" => &[R(0), R(1)],
        "CLOSURE" => &[R(0)],
        "DELEGATE" => &[R(0), R(1), R(2)],
        "CLONE" | "TYPEOF" => &[R(0), R(1)],
        "PUSHTRAP" | "THROW" | "CLASS" => &[R(0)],
        "DMOVE" => &[R(0), R(1), R(2), R(3)],
        "YIELD" => &[R(0)],
        "RESUME" => &[R(0), R(1)],
        "FOREACH" | "POSTFOREACH" => &[R(0), R(1), R(2), R(3)],
        _ => &[],
    }
}

fn literal_operands(name: &str) -> &'static [usize] {
    match name {
        "LOAD" | "GETK" | "PREPCALLK" => &[1],
        "DLOAD" => &[1, 3],
        _ => &[],
    }
}

fn check_function(f: &Func, path: &str, problems: &mut Vec<String>) {
    let name = if f.name.ty == OT_STRING { f.name.value_str() } else { "<anonymous>".to_string() };
    let whr = if path.is_empty() { name } else { format!("{path}/{name}") };
    let count = f.instructions.len() as i64;
    let stack = f.stacksize as i64;
    if !(f.parameters.len() as i64 <= stack && stack <= MAX_STACK) {
        problems.push(format!(
            "{whr}: stack size {} cannot hold {} parameter(s) or exceeds the VM limit of {MAX_STACK}",
            f.stacksize,
            f.parameters.len()
        ));
    }
    for (pc, ins) in f.instructions.iter().enumerate() {
        let opname = OPS.get(ins.op as usize).map(|s| s.to_string()).unwrap_or_else(|| format!("opcode {}", ins.op));
        let args = [ins.arg0 as i64, ins.arg1 as i64, ins.arg2 as i64, ins.arg3 as i64];
        for spec in register_operands(&opname) {
            let regs: Vec<i64> = match *spec {
                Operand::R(i) => vec![args[i]],
                Operand::N(b, c) => {
                    let n = args[c];
                    if n > 0 { (args[b]..args[b] + n).collect() } else { vec![] }
                }
            };
            for reg in regs {
                if reg >= stack {
                    if opname == "CALL" && reg == 0xFF {
                        problems.push(format!(
                            "{whr}: instruction {pc} CALL discards its result into register -1 (0xFF); this VM stores a \
                             resumed callee's value there and writes past the frame (stack {})",
                            f.stacksize
                        ));
                    } else {
                        problems.push(format!("{whr}: instruction {pc} {opname} uses register {reg} but the frame only has {}", f.stacksize));
                    }
                }
            }
        }
        for &i in literal_operands(&opname) {
            let v = args[i];
            if !(0 <= v && v < f.literals.len() as i64) {
                problems.push(format!(
                    "{whr}: instruction {pc} {opname}: literal index {v} is outside the table ({} entries)",
                    f.literals.len()
                ));
                break;
            }
        }
        if opname == "CLOSURE" && !(0 <= args[1] && args[1] < f.functions.len() as i64) {
            problems.push(format!("{whr}: instruction {pc} CLOSURE refers to prototype {} but only {} exist", args[1], f.functions.len()));
        }
        if matches!(opname.as_str(), "JMP" | "JZ" | "JNZ" | "AND" | "OR" | "PUSHTRAP") {
            let target = pc as i64 + 1 + args[1];
            if !(0 <= target && target <= count) {
                problems.push(format!("{whr}: instruction {pc} {opname} jumps to {target}, outside 0..{count}"));
            }
        }
    }
    for (var, slot, start, end) in &f.localvarinfos {
        if *slot as i64 >= stack {
            problems.push(format!("{whr}: local '{}' sits in register {slot}, outside the {}-register frame", var.value_str(), f.stacksize));
        }
        // a start one past the end is the retail convention; only ranges outside the code are faults
        if (*start.max(end)) as i64 > count {
            problems.push(format!("{whr}: local '{}' is live over instructions {start}..{end}, outside 0..{count}", var.value_str()));
        }
    }
    for (line, pc) in &f.lineinfos {
        if (*pc as i64) >= count.max(1) {
            problems.push(format!("{whr}: line info for source line {line} points at instruction {pc}, outside 0..{}", count - 1));
        }
    }
    for (kind, _src, var) in &f.outervalues {
        if *kind > 2 {
            problems.push(format!("{whr}: outer value '{}' has unknown kind {kind}", var.value_str()));
        }
    }
    for child in &f.functions {
        check_function(child, path, problems);
    }
}

/// `validate_nut`: everything that would make the game's VM misbehave (empty = consistent).
pub fn validate_nut(f: &Func) -> Vec<String> {
    let mut problems = vec![];
    check_function(f, "", &mut problems);
    problems
}

fn require_valid(f: &Func, tier: &str) -> B<()> {
    let problems = validate_nut(f);
    if problems.is_empty() {
        return Ok(());
    }
    let hint = if tier == "source" {
        "This is a compiler bug for this construct: make the same edit in the annotated listing (script.nut, --tier asm) instead."
    } else {
        "Fix the listed instruction(s) in the annotated listing."
    };
    let more = if problems.len() > 1 { format!(" (+{} more)", problems.len() - 1) } else { String::new() };
    Err(BuildError::plain(format!("refusing to write a script the VM cannot run: {}{more}. {hint}", problems[0])))
}

// ---------------------------------------------------------------------------------------------- the two build paths

/// One row of `functions_report`.
#[derive(Clone, Debug, PartialEq)]
pub struct FnReport {
    pub function: String,
    pub name: Option<String>,
    pub reused: bool,
    pub instructions: usize,
    pub children: usize,
    pub children_reused: usize,
}

/// The `info` dict of a build.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildInfo {
    pub tier: &'static str,
    pub functions: usize,
    /// source builds only
    pub reused: Option<usize>,
    pub compiled: Option<usize>,
    pub report: Vec<FnReport>,
}

impl BuildInfo {
    /// The keys `cmd_compile` / `cmd_pack` print (everything but `functions_report`).
    fn fields(&self, out: &mut Py) {
        out.set("tier", self.tier).set("functions", self.functions);
        if let (Some(r), Some(c)) = (self.reused, self.compiled) {
            out.set("reused", r).set("compiled", c);
        }
    }
}

fn count_funcs(f: &Func) -> usize {
    1 + f.functions.iter().map(count_funcs).sum::<usize>()
}

/// `looks_like_listing`: the annotated disassembly starts lines with `[   0] OPCODE`.
pub fn looks_like_listing(text: &str) -> bool {
    let c: Vec<char> = text.chars().collect();
    let ws = |ch: char| ch.is_whitespace() || matches!(ch, '\x1c'..='\x1f');
    let starts = std::iter::once(0).chain(c.iter().enumerate().filter(|p| *p.1 == '\n').map(|p| p.0 + 1));
    for s in starts {
        let mut i = s;
        while i < c.len() && ws(c[i]) {
            i += 1;
        }
        if c.get(i) != Some(&'[') {
            continue;
        }
        i += 1;
        while i < c.len() && ws(c[i]) {
            i += 1;
        }
        let d = i;
        while i < c.len() && c[i].is_ascii_digit() {
            i += 1;
        }
        if i == d || c.get(i) != Some(&']') {
            continue;
        }
        i += 1;
        let w = i;
        while i < c.len() && ws(c[i]) {
            i += 1;
        }
        if i > w && c.get(i).is_some_and(|ch| ch.is_ascii_uppercase()) {
            return true;
        }
    }
    false
}

/// `assembly_build`: the annotated listing, bit-exact.
pub fn assembly_build(text: &str) -> B<(Vec<u8>, BuildInfo)> {
    let af = cnut::assemble_nut(text).map_err(|e| BuildError::plain(format!("assembly failed: {e}")))?;
    let func = cnut::pack_asm(&af).map_err(|e| BuildError::plain(format!("assembly failed: {e}")))?;
    let data = cnut::build(&func);
    // prove the result parses and rebuilds before anyone writes it to a pack
    let reparsed = cnut::parse(&data).map_err(|e| BuildError::other("ValueError", e))?;
    if cnut::build(&reparsed) != data {
        return Err(BuildError::plain("assembled bytecode does not round-trip through the parser"));
    }
    require_valid(&reparsed, "asm")?;
    let functions = count_funcs(&reparsed);
    Ok((data, BuildInfo { tier: "asm", functions, reused: None, compiled: None, report: vec![] }))
}

/// name -> position, only for names that occur exactly once
fn unique_name_index<T>(items: &[T], name_of: impl Fn(&T) -> Option<String>) -> HashMap<String, usize> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut dup: HashSet<String> = HashSet::new();
    for (i, it) in items.iter().enumerate() {
        let Some(n) = name_of(it) else { continue };
        if seen.contains_key(&n) {
            dup.insert(n);
        } else {
            seen.insert(n, i);
        }
    }
    seen.retain(|n, _| !dup.contains(n));
    seen
}

fn proto_name(f: &Func) -> Option<String> {
    if f.name.ty == OT_STRING { Some(f.name.value_str()) } else { None }
}

fn compile_function(
    node: &FuncNode,
    orig_node: Option<&FuncNode>,
    orig_func: Option<&Func>,
    reuse: bool,
    report: &mut Vec<FnReport>,
    path: &str,
) -> B<(Func, bool)> {
    let kids = direct_closures(node);
    let kids_orig = orig_node.map(direct_closures).unwrap_or_default();
    // children are matched by unique name, not position: inserting one function must not recompile the rest
    let orig_by_name = unique_name_index(&kids_orig, |k| k.name.clone());
    let orig_funcs: &[Func] = orig_func.map(|f| f.functions.as_slice()).unwrap_or(&[]);
    let funcs_by_name = unique_name_index(orig_funcs, proto_name);
    let mut child_protos = vec![];
    let mut child_reused = vec![];
    for (i, kid) in kids.iter().enumerate() {
        let oi = match &kid.name {
            Some(n) => orig_by_name.get(n).copied(),
            None => (i < kids_orig.len()).then_some(i),
        };
        let fi = match &kid.name {
            Some(n) => funcs_by_name.get(n).copied(),
            None => (i < orig_funcs.len()).then_some(i),
        };
        let kid_name = format!("{path}/{}", kid.name.clone().unwrap_or_else(|| format!("<closure {i}>")));
        let (proto, was) = compile_function(kid, oi.map(|o| kids_orig[o]), fi.map(|f| &orig_funcs[f]), reuse, report, &kid_name)?;
        child_protos.push(proto);
        child_reused.push(was);
    }
    if reuse
        && let (Some(on), Some(of)) = (orig_node, orig_func)
            && key_f(node) == key_f(on) {
                report.push(FnReport { function: path.to_string(), name: node.name.clone(), reused: true, instructions: 0, children: 0, children_reused: 0 });
                return Ok((of.clone(), true));
            }
    let mut name = node.name.clone();
    if name.is_none()
        && let Some(of) = orig_func
            && of.name.ty == OT_STRING {
                name = Some(of.name.value_str());
            }
    let sourcename = orig_func.map(|f| f.sourcename.clone()).unwrap_or(Obj { ty: OT_STRING, val: Val::Str("script.nut".into()) });
    let nchildren = child_protos.len();
    let func = Gen::new(node, child_protos, name, sourcename).compile()?;
    report.push(FnReport {
        function: path.to_string(),
        name: node.name.clone(),
        reused: false,
        instructions: func.instructions.len(),
        children: nchildren,
        children_reused: child_reused.iter().filter(|&&x| x).count(),
    });
    Ok((func, false))
}

/// `source_build`: compile the readable source; unchanged functions are copied from `original`.
pub fn source_build(text: &str, original: Option<&[u8]>, reuse: bool) -> B<(Vec<u8>, BuildInfo)> {
    let new_mod = parse_source(text)?;
    let mut orig_mod = None;
    let mut orig_func = None;
    if let Some(orig) = original {
        orig_func = Some(cnut::parse(orig).map_err(|e| BuildError::other("ValueError", e))?);
        let (orig_text, _) = crate::squirrel::decompile_bytes(orig, "original.cnut").map_err(|e| BuildError::other("Exception", e))?;
        match parse_source(&orig_text) {
            Ok(m) => orig_mod = Some(m),
            Err(e) if e.exc.is_none() => {
                if reuse {
                    // without a parsable original nothing can be proven unchanged: compile everything
                    orig_func = None;
                } else {
                    return Err(BuildError::plain(format!("the original script did not parse: {}", e.text())));
                }
            }
            Err(e) => return Err(e),
        }
    }
    let mut report = vec![];
    let (func, _) = compile_function(&new_mod, orig_mod.as_ref(), orig_func.as_ref(), reuse, &mut report, "main")?;
    let data = cnut::build(&func);
    // the game's VM does not bounds-check register operands: refuse what would crash at scene load
    require_valid(&func, "source")?;
    let reused = report.iter().filter(|r| r.reused).count();
    let compiled = report.len() - reused;
    Ok((data, BuildInfo { tier: "source", functions: count_funcs(&func), reused: Some(reused), compiled: Some(compiled), report }))
}

/// `build_text`: pick the tier (auto = listing or source) and build.
pub fn build_text(text: &str, original: Option<&[u8]>, tier: &str, reuse: bool) -> B<(Vec<u8>, BuildInfo)> {
    let mut tier = tier.to_lowercase();
    if tier == "auto" {
        tier = if looks_like_listing(text) { "asm".into() } else { "source".into() };
    }
    match tier.as_str() {
        "asm" => assembly_build(text),
        "source" => source_build(text, original, reuse),
        other => Err(BuildError::plain(format!("unknown tier {}", str_repr(other)))),
    }
}

// ---------------------------------------------------------------------------------------------- pack staging

fn cnut_dir(root: &Path) -> PathBuf {
    root.join("game_data").join("packs").join("script")
}

/// `area_paths`: (original .cnut, RomFS pack path, member) of a script area.
pub fn area_paths(root: &Path, area: &str) -> B<(PathBuf, String, String)> {
    let area = area.replace('\\', "/");
    let area = area.trim_matches('/');
    let rel_orig: PathBuf = ["game_data", "packs", "script"].iter().collect::<PathBuf>().join(area).join("script.cnut");
    let orig = root.join(&rel_orig);
    if !orig.is_file() {
        return Err(BuildError::plain(format!(
            "no extracted script at {} (run python tools/extract_game_data.py --all)",
            lt::pstr(&rel_orig)
        )));
    }
    let rel_pack = PathBuf::from("game_data").join("romfs").join("script").join(format!("{area}.pack"));
    if !root.join(&rel_pack).is_file() {
        return Err(BuildError::plain(format!("no retail pack at {}", lt::pstr(&rel_pack))));
    }
    Ok((orig, format!("script/{area}.pack"), "script.cnut".into()))
}

/// `save_to_mod`: write build/script_edits/<area>/script.cnut and stage the pack in `mod_dir`.
pub fn save_to_mod(root: &Path, data: &[u8], area: &str, mod_dir: &Path) -> B<Py> {
    let (_, pack_rel, member) = area_paths(root, area)?;
    let rel_out = PathBuf::from("build").join("script_edits").join(area.replace('/', "_")).join("script.cnut");
    let out = root.join(&rel_out);
    std::fs::create_dir_all(out.parent().unwrap()).map_err(|e| BuildError::other("OSError", e.to_string()))?;
    std::fs::write(&out, data).map_err(|e| BuildError::other("OSError", e.to_string()))?;
    let st = crate::modfs::stage_member(root, &pack_rel, &member, data, mod_dir, Some(&root.join("build").join("staged")))
        .map_err(|e| BuildError::other("ExportError", e))?;
    let mut info = Py::dict();
    info.set("compiled_file", lt::pstr(&rel_out))
        .set("pack", st.pack)
        .set("member", st.member)
        .set("replacement", lt::pstr(&out))
        .set("mod_file", lt::pstr(&st.mod_file))
        .set("size", st.size)
        .set("original_size", st.original_size)
        .set("sha256", st.sha256);
    Ok(info)
}

// ---------------------------------------------------------------------------------------------- index

/// `organize_scripts.resolve_readable_info`: (category, folder, description) of a script pack.
pub fn resolve_readable_info(pack_id: &str) -> (String, String, String) {
    const SCENARIO: [(&str, &str); 18] = [
        ("a_000", "System_Boot_InitialEvent"),
        ("a_010", "Cobblestone_Prologue_Departure"),
        ("a_020", "Heliodor_Kingdom_PrisonEscape"),
        ("a_030", "Manglegrove_ChurchOfGuidingLight"),
        ("a_050", "Hotto_Steppe_MountHuji"),
        ("a_060", "Gallopolis_Sultanate_SandshipCircus"),
        ("a_070", "Gondolia_SeaGates_Tournament"),
        ("a_080", "Octagonia_MaskedMartialArts_Arena"),
        ("a_090", "Dundrasil_Ruins_Rain"),
        ("a_100", "PhnomNonh_Mural_Curse"),
        ("a_110", "Sniflheim_FrozenKingdom_RoyalLibrary"),
        ("a_120", "Sniflheim_Krystalinda_Snowfield"),
        ("a_130", "Arboria_SacredHighRoad"),
        ("a_140", "FirstForest_HeartOfYggdrasil"),
        ("a_150", "Nautica_SunkenCity_Strand"),
        ("a_160", "LastBastion_HeliodorDefense"),
        ("a_170", "HavensAbove_FortressOfFear"),
        ("a_180", "TrialIsle_CalasmosAwakening_Postgame"),
    ];
    const BOSS: [(&str, &str); 22] = [
        ("b001", "Boss_TrickyDevil"),
        ("b002", "Boss_GrimGryphon"),
        ("b003", "Boss_JarDeFrange"),
        ("b004", "Boss_GoldenGlobe"),
        ("b005", "Boss_GryphonTrio"),
        ("b008", "Boss_SlayerOfTheSands"),
        ("b010", "Boss_VampireLord"),
        ("b015", "Boss_DoraInGrey"),
        ("b020", "Boss_Tentacular"),
        ("b030", "Boss_SpiderMonster"),
        ("b040", "Boss_JasperUnbound"),
        ("b060", "Boss_MordegonLordOfShadows"),
        ("b070", "Boss_MordegonDragon"),
        ("b080", "Boss_Avarith"),
        ("b090", "Boss_Indignus"),
        ("b100", "Boss_BlindHatred"),
        ("b110", "Boss_MaliciousFiend"),
        ("b120", "Boss_Krystalinda"),
        ("b150", "Boss_Gyldygga"),
        ("b160", "Boss_Alizarin"),
        ("b170", "Boss_Tatsunaga"),
        ("b200", "Boss_CalasmosSupremeEvil"),
    ];
    const DUNGEON: [(&str, &str); 15] = [
        ("d001", "Dungeon_Heliodor_Sewers"),
        ("d002", "Dungeon_Manglegrove_Hollow"),
        ("d003", "Dungeon_Kingsbarrow"),
        ("d004", "Dungeon_GrottaDellaFonte"),
        ("d008", "Dungeon_CavernsUnderOctagonia"),
        ("d010", "Dungeon_DundrasilRuins_Underground"),
        ("d013", "Dungeon_CrypticCrypt"),
        ("d015", "Dungeon_OtherSide_MuralWorld"),
        ("d018", "Dungeon_RoyalLibrary"),
        ("d021", "Dungeon_EerieEyrie"),
        ("d025", "Dungeon_MountHuji_Volcano"),
        ("d028", "Dungeon_FortressOfFear"),
        ("d030", "Dungeon_DiscipleTrial"),
        ("d035", "Dungeon_SageTrial"),
        ("d040", "Dungeon_LuminaryTrial"),
    ];
    const MAP: [(&str, &str); 18] = [
        ("m001", "Map_CobblestoneFalls"),
        ("m005", "Map_CobblestoneTor"),
        ("m010", "Map_HeliodorRegion"),
        ("m011", "Map_HeliodorianFoothills"),
        ("m015", "Map_Manglegrove"),
        ("m020", "Map_HottoSteppe"),
        ("m025", "Map_GallopolisDesert"),
        ("m030", "Map_LagunaDiGondolia"),
        ("m035", "Map_ZwaardsrustRegion"),
        ("m040", "Map_DundrasilRegion"),
        ("m045", "Map_SniflheimRegion"),
        ("m050", "Map_Snaerfelt"),
        ("m055", "Map_MeddleForest"),
        ("m060", "Map_FirstForest"),
        ("m065", "Map_ChampsSauvages"),
        ("m070", "Map_EmeraldCoast"),
        ("m080", "Map_TheStand"),
        ("m090", "Map_InsulaIslands"),
    ];
    const TICKINGTON: [(&str, &str); 24] = [
        ("p101", "Tickington_DQ1_Galenholm"),
        ("p102", "Tickington_DQ1_Cantlin"),
        ("p103", "Tickington_DQ2_Moonbrooke"),
        ("p104", "Tickington_DQ2_Cannock"),
        ("p105", "Tickington_DQ3_Aliahan"),
        ("p106", "Tickington_DQ3_ErdrickAltar"),
        ("p107", "Tickington_DQ4_Burland"),
        ("p108", "Tickington_DQ4_Endor"),
        ("p109", "Tickington_DQ5_Gotha"),
        ("p110", "Tickington_DQ5_Whealbrook"),
        ("p111", "Tickington_DQ6_WeaverPeak"),
        ("p112", "Tickington_DQ6_Somnia"),
        ("p113", "Tickington_DQ7_Ballymoss"),
        ("p114", "Tickington_DQ7_Estard"),
        ("p115", "Tickington_DQ8_Trodain"),
        ("p116", "Tickington_DQ8_ChateauFelix"),
        ("p117", "Tickington_DQ9_AngelFalls"),
        ("p118", "Tickington_DQ9_Observatory"),
        ("p119", "Tickington_DQ10_Rendarche"),
        ("p120", "Tickington_DQ10_GranZell"),
        ("p201", "Tickington_LabyrinthOfMemories_Tier1"),
        ("p202", "Tickington_LabyrinthOfMemories_Tier2"),
        ("p203", "Tickington_LabyrinthOfMemories_Tier3"),
        ("p204", "Tickington_LabyrinthOfMemories_Tier4"),
    ];
    let t3 = |a: &str, b: String, c: String| (a.to_string(), b, c);
    if let Some((prefix, cs_num)) = pack_id.split_once("_cs_") {
        // split("_cs_")[1] is the text up to a second "_cs_"
        let cs_num = cs_num.split("_cs_").next().unwrap_or("");
        let base = SCENARIO.iter().find(|(k, _)| *k == prefix).map(|(_, v)| v.to_string()).unwrap_or_else(|| prefix.to_string());
        return t3("Cutscenes", format!("{base}_Cutscene_{cs_num}"), format!("Cutscene sequence {cs_num} in {base}"));
    }
    let suffixed = |k: &str, v: &str| {
        let suffix = pack_id[k.len()..].trim_start_matches('_');
        if suffix.is_empty() { v.to_string() } else { format!("{v}_{suffix}") }
    };
    for (k, v) in SCENARIO {
        if pack_id.starts_with(k) {
            return t3("Scenarios", suffixed(k, v), format!("Main story scenario logic for {v}"));
        }
    }
    for (k, v) in BOSS {
        if pack_id.starts_with(k) {
            return t3("Boss_Battles", suffixed(k, v), format!("Boss battle script for {v}"));
        }
    }
    for (k, v) in DUNGEON {
        if pack_id.starts_with(k) {
            return t3("Dungeons", suffixed(k, v), format!("Dungeon event script for {v}"));
        }
    }
    for (k, v) in MAP {
        if pack_id.starts_with(k) {
            return t3("Overworld_Fields", suffixed(k, v), format!("Overworld field logic for {v}"));
        }
    }
    for (k, v) in TICKINGTON {
        if pack_id.starts_with(k) {
            return t3("Tickington_Past_Worlds", suffixed(k, v), format!("Tickington Echoes of an Elusive Age altar script for {v}"));
        }
    }
    if pack_id.starts_with("y_") {
        return t3("StreetPass_Yocchi_Quests", format!("Yocchi_Quest_{pack_id}"), format!("StreetPass Yocchi village quest: {pack_id}"));
    }
    if pack_id.starts_with('b') {
        return t3("Battles", format!("Battle_Encounter_{pack_id}"), format!("Battle encounter script: {pack_id}"));
    }
    if pack_id.starts_with('m') {
        return t3("Fields", format!("Field_Area_{pack_id}"), format!("Field area script: {pack_id}"));
    }
    if pack_id.starts_with('d') {
        return t3("Dungeons", format!("Dungeon_Area_{pack_id}"), format!("Dungeon area script: {pack_id}"));
    }
    t3("General", format!("System_{pack_id}"), format!("General script pack: {pack_id}"))
}

fn all_digits(s: &str, n: usize) -> bool {
    s.chars().count() == n && s.chars().all(|c| c.is_ascii_digit())
}

/// `describe_area`: (category, readable title, one-line description) of a script pack.
pub fn describe_area(area: &str) -> (String, String, String) {
    let special: &[(&str, &str, &str, &str)] = &[
        ("a000_area", "System", "Area_Event_Framework", "Per-map event entry points (StartEvent/TrgEvent wrappers) shared by every area"),
        ("base", "System", "Script_Base_Library", "Thread/event runtime helpers used by the script packs"),
        ("common", "System", "Common_Scenario_Library", "Scenario, quest and shop helpers shared by every chapter"),
        ("c_com", "System", "Cutscene_Common_Library", "Helpers shared by the cutscene scripts"),
        ("cs_viewer", "System", "Cutscene_Viewer", "Cutscene viewer mode"),
        ("camp", "System", "Camp_System", "Camp menu script"),
        ("dive", "System", "Dive_Minigame", "Diving minigame script"),
        ("past", "System", "Past_World_System", "Past-world transition script"),
        ("world", "System", "World_Map_System", "World-map script"),
        ("worldc", "System", "World_Map_Common", "World-map common script"),
    ];
    if let Some((_, c, t, d)) = special.iter().find(|s| s.0 == area) {
        return (c.to_string(), t.to_string(), d.to_string());
    }
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    // c_\d+(?:_\d+)?
    if let Some(rest) = area.strip_prefix("c_") {
        let ok = match rest.split_once('_') {
            Some((a, b)) => digits(a) && digits(b),
            None => digits(rest),
        };
        if ok {
            return (
                "Cutscenes".into(),
                format!("Cutscene_Chapter_{area}"),
                format!("Cutscene chapter container {area} (its child packs hold the individual scenes)"),
            );
        }
    }
    // f\d{3}c?
    if let Some(rest) = area.strip_prefix('f')
        && (all_digits(rest, 3) || (rest.ends_with('c') && all_digits(&rest[..rest.len() - 1], 3))) {
            return ("Fields".into(), format!("Field_Script_{area}"), format!("Overworld/field event script {area}"));
        }
    if let Some(rest) = area.strip_prefix('p')
        && all_digits(rest, 3) {
            return ("General".into(), format!("Scene_Script_{area}"), format!("Standalone scene script pack {area}"));
        }
    if area.starts_with("k_") && area.contains("_cs_") {
        return ("Cutscenes".into(), format!("Cutscene_{area}"), format!("Cutscene sequence {area}"));
    }
    resolve_readable_info(area)
}

/// `str(value)` of a JSON value, as Python prints it.
fn py_str(v: &Py) -> String {
    match v {
        Py::Str(s) => s.clone(),
        other => py_repr(other),
    }
}

fn py_repr(v: &Py) -> String {
    match v {
        Py::Null => "None".into(),
        Py::Bool(b) => if *b { "True" } else { "False" }.into(),
        Py::Int(i) => i.to_string(),
        Py::Float(f) => float_repr(*f),
        Py::Str(s) => str_repr(s),
        Py::List(l) => format!("[{}]", l.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Py::Dict(d) => format!("{{{}}}", d.iter().map(|(k, v)| format!("{}: {}", str_repr(k), py_repr(v))).collect::<Vec<_>>().join(", ")),
    }
}

fn truthy(v: Option<&Py>) -> bool {
    v.is_some_and(lt::truthy)
}

fn cp1252(b: &[u8]) -> Option<String> {
    const HI: [u32; 32] = [
        0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0, 0, 0x2018,
        0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
    ];
    b.iter()
        .map(|&x| match x {
            0x80..=0x9F => match HI[(x - 0x80) as usize] {
                0 => None,
                c => char::from_u32(c),
            },
            _ => Some(x as char),
        })
        .collect()
}

/// `load_natives`: native engine functions with their summaries (symbols.json + orchestration/naming/out).
pub fn load_natives(root: &Path) -> Py {
    let mut out = Py::dict();
    let symbols = std::fs::read_to_string(root.join("symbols.json"))
        .ok()
        .and_then(|t| json::loads(&t).ok())
        .and_then(|v| v.get("symbols").cloned())
        .unwrap_or(Py::List(vec![]));
    let mut by_addr: HashMap<String, String> = HashMap::new();
    for entry in symbols.as_list().unwrap_or(&[]) {
        if entry.get("source").and_then(Py::as_str) != Some("native_engine_table") {
            continue;
        }
        let Some(name) = entry.get("name").filter(|n| lt::truthy(n)) else { continue };
        let name = py_str(name);
        let mut row = Py::dict();
        row.set("address", entry.get("address").cloned().unwrap_or(Py::Null));
        row.set("summary", entry.get("description").filter(|d| lt::truthy(d)).cloned().unwrap_or(Py::Str(String::new())));
        out.set(&name, row);
        if truthy(entry.get("address")) {
            by_addr.insert(py_str(entry.get("address").unwrap()).to_lowercase(), name);
        }
    }
    let naming = root.join("orchestration").join("naming").join("out");
    if naming.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&naming)
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        files.retain(|p| {
            let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            n.starts_with("n_") && n.ends_with(".json")
        });
        files.sort_by_key(|p| p.to_string_lossy().to_lowercase());
        for path in files {
            let Ok(raw) = std::fs::read(&path) else { continue };
            let text = match String::from_utf8(raw.clone()) {
                Ok(t) => t,
                Err(_) => match cp1252(&raw) {
                    Some(t) => t,
                    None => continue,
                },
            };
            if text.starts_with('\u{feff}') {
                continue; // json.loads refuses a BOM
            }
            let Ok(rows) = json::loads(&text) else { continue };
            let Some(rows) = rows.as_list() else { continue };
            for row in rows {
                if !matches!(row, Py::Dict(_)) {
                    continue;
                }
                let addr = row.get("address").map(py_str).unwrap_or_default().to_lowercase();
                let Some(name) = by_addr.get(&addr) else { continue };
                let summary = row.get("summary").filter(|s| lt::truthy(s));
                if let Some(summary) = summary {
                    let address = out.get(name).and_then(|r| r.get("address")).map(py_str).unwrap_or_default();
                    let src = row.get("name").map(py_str).unwrap_or_default();
                    let text = format!("{} (native at {address}, source {src})", py_str(summary));
                    let doc = row.get("name").cloned().unwrap_or(Py::Null);
                    if let Some(mut r) = out.get(name).cloned() {
                        r.set("summary", text).set("documented_as", doc);
                        out.set(name, r);
                    }
                }
            }
        }
    }
    out
}

/// `_strip_code`: drop a trailing `//` comment, respecting simple string literals.
fn strip_code(line: &str) -> String {
    let mut out: Vec<char> = vec![];
    let (mut in_str, mut escaped) = (false, false);
    for c in line.chars() {
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            continue;
        }
        if c == '/' && out.last() == Some(&'/') {
            break;
        }
        out.push(c);
    }
    out.into_iter().collect()
}

const NON_CALLS: [&str; 11] = ["if", "while", "for", "switch", "function", "return", "typeof", "local", "delegate", "catch", "sizeof"];

fn ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}
fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
fn py_ws(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

/// `FUNC_RE.match(code)` -> (name, params stripped)
fn func_re(c: &[char]) -> Option<(String, String)> {
    let mut i = 0;
    while i < c.len() && py_ws(c[i]) {
        i += 1;
    }
    let f: Vec<char> = "function".chars().collect();
    if !c[i..].starts_with(&f) {
        return None;
    }
    i += 8;
    let w = i;
    while i < c.len() && py_ws(c[i]) {
        i += 1;
    }
    if i == w || !c.get(i).is_some_and(|&ch| ident_start(ch)) {
        return None;
    }
    let s = i;
    while i < c.len() && ident_char(c[i]) {
        i += 1;
    }
    let name: String = c[s..i].iter().collect();
    while i < c.len() && py_ws(c[i]) {
        i += 1;
    }
    if c.get(i) != Some(&'(') {
        return None;
    }
    let close = (i + 1..c.len()).find(|&k| c[k] == ')')?;
    let params: String = c[i + 1..close].iter().collect();
    Some((name, params.trim_matches(py_ws).to_string()))
}

/// `CALL_RE.finditer(code)` names
fn call_names(c: &[char]) -> Vec<String> {
    let is_w = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() {
        if ident_start(c[i]) && (i == 0 || !is_w(c[i - 1])) {
            let mut j = i;
            while j < c.len() && ident_char(c[j]) {
                j += 1;
            }
            let mut k = j;
            while k < c.len() && py_ws(c[k]) {
                k += 1;
            }
            if c.get(k) == Some(&'(') {
                out.push(c[i..j].iter().collect());
                i = k + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// `scan_decompiled`: (functions, native-use names, calls by function in first-seen order).
pub fn scan_decompiled(text: &str, natives: &HashSet<String>) -> (Vec<Py>, Vec<String>, Vec<(String, Vec<String>)>) {
    let mut funcs = vec![];
    let mut stack: Vec<(String, i64)> = vec![];
    let mut depth = 0i64;
    let mut calls: Vec<(String, Vec<String>)> = vec![];
    let mut native_hits: std::collections::BTreeSet<String> = Default::default();
    let mut current = "<top>".to_string();
    fn entry<'a>(calls: &'a mut Vec<(String, Vec<String>)>, k: &str) -> &'a mut Vec<String> {
        let pos = match calls.iter().position(|(n, _)| n == k) {
            Some(p) => p,
            None => {
                calls.push((k.to_string(), vec![]));
                calls.len() - 1
            }
        };
        &mut calls[pos].1
    }
    entry(&mut calls, &current);
    for (index, raw) in lt::py_splitlines(text).into_iter().enumerate() {
        let code = strip_code(raw);
        let cc: Vec<char> = code.chars().collect();
        let m = func_re(&cc);
        if let Some((name, args)) = &m {
            let mut f = Py::dict();
            f.set("name", name.as_str()).set("params", args.as_str()).set("line", index + 1);
            funcs.push(f);
            stack.push((current.clone(), depth));
            current = name.clone();
            entry(&mut calls, &current);
        }
        for name in call_names(&cc) {
            if NON_CALLS.contains(&name.as_str()) {
                continue;
            }
            if natives.contains(&name) {
                native_hits.insert(name.clone());
            }
            entry(&mut calls, &current).push(name);
        }
        depth += cc.iter().filter(|&&c| c == '{').count() as i64 - cc.iter().filter(|&&c| c == '}').count() as i64;
        while m.is_none() && stack.last().is_some_and(|s| depth <= s.1) {
            current = stack.pop().unwrap().0;
        }
    }
    (funcs, native_hits.into_iter().collect(), calls)
}

/// `Path.read_text(encoding="utf-8", errors="replace")` with universal newlines.
pub fn read_text_universal(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace("\r\n", "\n").replace('\r', "\n")
}

/// `time.strftime("%Y-%m-%d %H:%M")` (local time).
pub fn local_minute() -> String {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTime {
            year: u16,
            month: u16,
            dow: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            ms: u16,
        }
        unsafe extern "system" {
            fn GetLocalTime(st: *mut SystemTime);
        }
        let mut st = SystemTime { year: 0, month: 0, dow: 0, day: 0, hour: 0, minute: 0, second: 0, ms: 0 };
        unsafe { GetLocalTime(&mut st) };
        format!("{:04}-{:02}-{:02} {:02}:{:02}", st.year, st.month, st.day, st.hour, st.minute)
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
        let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
        // civil-from-days (UTC)
        let z = days + 719468;
        let era = z.div_euclid(146097);
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + (m <= 2) as i64;
        format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
    }
}

/// `build_index`: game_assets/scripts/script_index.json for the editor.
pub fn build_index(root: &Path, out_path: &Path) -> std::io::Result<Py> {
    let natives = load_natives(root);
    let native_names: HashSet<String> = match &natives {
        Py::Dict(d) => d.iter().map(|(k, _)| k.clone()).collect(),
        _ => HashSet::new(),
    };
    let base = root.join("game_assets").join("scripts").join("packs").join("script");
    let mut areas: Vec<String> = std::fs::read_dir(&base)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().join("script.decompiled.nut").is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    areas.sort();
    let scanned: Vec<(String, String, (Vec<Py>, Vec<String>, Vec<(String, Vec<String>)>))> = {
        use rayon::prelude::*;
        areas
            .par_iter()
            .map(|area| {
                let text = read_text_universal(&std::fs::read(base.join(area).join("script.decompiled.nut")).unwrap_or_default());
                let s = scan_decompiled(&text, &native_names);
                (area.clone(), text, s)
            })
            .collect()
    };
    let mut scripts = Py::dict();
    let mut defined: HashMap<String, HashSet<String>> = HashMap::new();
    let mut callers: HashMap<String, Vec<Py>> = HashMap::new();
    let mut nfuncs = 0usize;
    for (area, text, (funcs, native_uses, calls)) in scanned {
        let (category, title, description) = describe_area(&area);
        nfuncs += funcs.len();
        for f in &funcs {
            if let Some(Py::Str(n)) = f.get("name") {
                defined.entry(n.clone()).or_default().insert(area.clone());
            }
        }
        for (caller, names) in &calls {
            let uniq: HashSet<&String> = names.iter().collect();
            for name in uniq {
                if caller.contains(name.as_str()) {
                    continue;
                }
                let mut r = Py::dict();
                r.set("script", area.as_str()).set("caller", caller.as_str());
                callers.entry(name.clone()).or_default().push(r);
            }
        }
        let mut s = Py::dict();
        s.set("lines", text.matches('\n').count() + 1)
            .set("functions", Py::List(funcs))
            .set("natives", native_uses)
            .set("pack", format!("script/{area}.pack"))
            .set("category", category)
            .set("title", title)
            .set("description", description)
            .set("source", format!("game_assets/scripts/packs/script/{area}/script.decompiled.nut"));
        scripts.set(&area, s);
    }
    // callers[name] keeps the area order, then the caller order inside an area (as Python appends)
    let mut names: Vec<&String> = callers.keys().collect();
    names.sort();
    let mut xrefs = Py::dict();
    for name in names {
        let Some(def) = defined.get(name) else { continue };
        let rows = &callers[name];
        let mut x = Py::dict();
        x.set("count", rows.len()).set("defined_in", def.len()).set("callers", Py::List(rows.iter().take(20).cloned().collect()));
        xrefs.set(name, x);
    }
    let nareas = match &scripts {
        Py::Dict(d) => d.len(),
        _ => 0,
    };
    let mut index = Py::dict();
    index
        .set("generated", local_minute())
        .set("areas", nareas)
        .set("functions", nfuncs)
        .set("natives", natives)
        .set("scripts", scripts)
        .set("xrefs", xrefs);
    std::fs::create_dir_all(out_path.parent().unwrap_or(Path::new(".")))?;
    crate::extract::write_text(out_path, &json::dumps_tight(&index, false))?;
    Ok(index)
}

// ---------------------------------------------------------------------------------------------- verify

/// One script of `verify`.
#[derive(Clone, Debug)]
pub struct VerifyRow {
    pub area: String,
    pub asm: bool,
    pub source: bool,
    pub identical: bool,
    pub reuse: bool,
    pub semantic: bool,
    pub bytes: usize,
    /// `f"{type(exc).__name__}: {exc}"` when the script raised
    pub error: Option<String>,
}

fn script_paths(root: &Path) -> Vec<PathBuf> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.file_name().is_some_and(|n| n == "script.cnut") {
                out.push(p);
            }
        }
    }
    let mut out = vec![];
    walk(&cnut_dir(root), &mut out);
    let key = |p: &PathBuf| p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
    out.sort_by_key(key);
    out
}

/// One script through both levels (the body of Python's verify loop).
pub fn verify_one(path: &Path) -> VerifyRow {
    let area = path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let rel = format!("script/{area}");
    let mut row = VerifyRow { area: area.clone(), asm: false, source: false, identical: false, reuse: false, semantic: false, bytes: 0, error: None };
    let res: B<()> = (|| {
        let data = std::fs::read(path).map_err(|e| BuildError::other("OSError", e.to_string()))?;
        let parsed = cnut::parse(&data).map_err(|e| BuildError::other("ValueError", e))?;
        let text_asm = cnut::disasm(&parsed, "").map_err(|e| BuildError::other("IndexError", e))?;
        let (rebuilt, _) = assembly_build(&text_asm)?;
        row.asm = rebuilt == data;
        let (src, _) = crate::squirrel::decompile_bytes(&data, &rel).map_err(|e| BuildError::other("Exception", e))?;
        let (full, _) = source_build(&src, Some(&data), false)?;
        row.source = cnut::parse(&full).is_ok();
        row.identical = full == data;
        let (reuse_bytes, _) = source_build(&src, Some(&data), true)?;
        row.reuse = reuse_bytes == data;
        if row.source {
            let (back, _) = crate::squirrel::decompile_bytes(&full, &rel).map_err(|e| BuildError::other("Exception", e))?;
            row.semantic = match (parse_source(&back), parse_source(&src)) {
                (Ok(a), Ok(b)) => semantic_key(&a) == semantic_key(&b),
                (Err(e), _) | (_, Err(e)) if e.exc.is_none() => false,
                (Err(e), _) | (_, Err(e)) => return Err(e),
            };
        }
        row.bytes = data.len();
        Ok(())
    })();
    if let Err(e) = res {
        row.error = Some(format!("{}: {}", e.type_name(), e.text()));
    }
    row
}

pub struct VerifyReport {
    pub rows: Vec<VerifyRow>,
    pub seconds: f64,
}

impl VerifyReport {
    /// Python counts each check as it passes, also for a script that raises later.
    fn ok(&self, f: impl Fn(&VerifyRow) -> bool) -> usize {
        self.rows.iter().filter(|r| f(r)).count()
    }
    pub fn failures(&self) -> Vec<&VerifyRow> {
        self.rows.iter().filter(|r| r.error.is_some() || !(r.asm && r.source && r.reuse && r.semantic)).collect()
    }
}

/// `verify`: every script through the listing and the source level (in parallel).
pub fn verify(root: &Path, limit: Option<usize>) -> VerifyReport {
    use rayon::prelude::*;
    let start = std::time::Instant::now();
    let mut paths = script_paths(root);
    if let Some(n) = limit.filter(|&n| n > 0) {
        paths.truncate(n);
    }
    let rows: Vec<VerifyRow> = paths.par_iter().map(|p| verify_one(p)).collect();
    VerifyReport { rows, seconds: start.elapsed().as_secs_f64() }
}

fn py_bool(b: bool) -> &'static str {
    if b { "True" } else { "False" }
}

pub fn verify_markdown(r: &VerifyReport) -> String {
    let n = r.rows.len();
    let mut lines: Vec<String> = vec![
        "# Squirrel script build coverage".into(),
        "".into(),
        "Generated by `python tools/script_build.py verify`. Two editing levels are measured: the".into(),
        "annotated assembly listing (bit-exact) and the readable `.nut` source (compiled by".into(),
        "`tools/script_build.py`).".into(),
        "".into(),
        "| Metric | Value |".into(),
        "|---|---|".into(),
        format!("| Scripts checked | {n} |"),
        format!("| Assembly listing rebuilds identical bytes | {} / {n} |", r.ok(|x| x.asm)),
        format!("| Source parses and compiles to valid CNUT | {} / {n} |", r.ok(|x| x.source)),
        format!("| Source compile is byte-identical to retail | {} / {n} |", r.ok(|x| x.identical)),
        format!("| Unchanged source rebuilds identical bytes (incremental reuse) | {} / {n} |", r.ok(|x| x.reuse)),
        format!("| Compiled source decompiles back to the same AST | {} / {n} |", r.ok(|x| x.semantic)),
        format!("| Wall time | {} s |", float_repr(lt::py_round(r.seconds, 1))),
        "".into(),
    ];
    let failures = r.failures();
    if failures.is_empty() {
        lines.push("No failures: every script round-trips through both levels.".into());
    } else {
        lines.push("## Scripts that need attention".into());
        lines.push("".into());
        lines.push("| Area | asm | parses | identical | reuse | semantic | error |".into());
        lines.push("|---|---|---|---|---|---|---|".into());
        for row in failures.iter().take(200) {
            match &row.error {
                Some(e) => lines.push(format!("| {} | None | None | None | None | None | {e} |", row.area)),
                None => lines.push(format!(
                    "| {} | {} | {} | {} | {} | {} |  |",
                    row.area,
                    py_bool(row.asm),
                    py_bool(row.source),
                    py_bool(row.identical),
                    py_bool(row.reuse),
                    py_bool(row.semantic)
                )),
            }
        }
    }
    lines.join("\n") + "\n"
}

// ---------------------------------------------------------------------------------------------- CLI (`python tools/script_build.py ...`)

fn read_source_text(root: &Path, src: &str) -> Result<String, String> {
    let p = lt::abs(root, src);
    match std::fs::read(&p) {
        Ok(b) => match String::from_utf8(b) {
            Ok(t) => Ok(t.replace("\r\n", "\n").replace('\r', "\n")),
            Err(_) => Err("\u{0}utf-8".into()),
        },
        Err(e) => Err(lt::os_error(&e, Path::new(src))),
    }
}

fn with_suffix_cnut(src: &str) -> PathBuf {
    let p = PathBuf::from(src);
    match p.file_name().map(|n| n.to_string_lossy().into_owned()) {
        Some(name) => {
            let stem = match name.rfind('.') {
                Some(i) if i > 0 => name[..i].to_string(),
                _ => name,
            };
            p.with_file_name(format!("{stem}.cnut"))
        }
        None => p,
    }
}

fn print_json(v: &Py) -> String {
    json::dumps_compact(v, false) + "\n"
}

fn errors_json(errors: &[String], tier: Option<&str>) -> String {
    let mut v = Py::dict();
    v.set("ok", false).set("errors", errors.to_vec());
    if let Some(t) = tier {
        v.set("tier", t);
    }
    print_json(&v)
}

fn exc_exit(e: BuildError) -> Exit {
    Exit::Err(format!("{}: {}", e.type_name(), e.text()))
}

struct BuildArgs {
    source: String,
    area: String,
    tier: String,
    no_reuse: bool,
    json: bool,
}

fn build_args(a: &lt::Args) -> R<BuildArgs> {
    let source = a.pos.get(1).cloned().ok_or_else(|| Exit::Usage("the following arguments are required: source, --area".into()))?;
    let area = a.opt("--area").map(str::to_string).ok_or_else(|| Exit::Usage("the following arguments are required: --area".into()))?;
    if a.pos.len() > 2 {
        return Err(Exit::Usage(format!("unrecognized arguments: {}", a.pos[2..].join(" "))));
    }
    let tier = a.opt("--tier").unwrap_or("auto").to_string();
    if !["auto", "source", "asm"].contains(&tier.as_str()) {
        return Err(Exit::Usage(format!("argument --tier: invalid choice: {} (choose from 'auto', 'source', 'asm')", str_repr(&tier))));
    }
    Ok(BuildArgs { source, area, tier, no_reuse: a.flag("--no-reuse"), json: a.flag("--json") })
}

fn cmd_compile(root: &Path, a: &lt::Args) -> R<String> {
    let b = build_args(a)?;
    let mut out = String::new();
    let text = match read_source_text(root, &b.source) {
        Ok(t) => t,
        Err(e) if e == "\u{0}utf-8" => return Err(Exit::Err("UnicodeDecodeError: 'utf-8' codec can't decode the source".into())),
        Err(e) => {
            let msg = format!("cannot read {}: {e}", lt::pstr(Path::new(&b.source)));
            if b.json {
                out += &errors_json(std::slice::from_ref(&msg), None);
            }
            out += &format!("error: {msg}\n");
            return Err(Exit::Code(out, 2));
        }
    };
    let original = match area_paths(root, &b.area) {
        Ok((orig, _, _)) => Some(std::fs::read(&orig).map_err(|e| Exit::Err(lt::os_error(&e, &orig)))?),
        Err(e) => return Err(Exit::Code(format!("error: {}\n", e.text()), 2)),
    };
    let (data, info) = match build_text(&text, original.as_deref(), &b.tier, !b.no_reuse) {
        Ok(r) => r,
        Err(e) if e.exc.is_none() => {
            let o = if b.json { errors_json(&[e.text()], Some(&b.tier)) } else { format!("error: {}\n", e.text()) };
            return Err(Exit::Code(o, 1));
        }
        Err(e) => return Err(exc_exit(e)),
    };
    let out_rel = match a.opt("--output").or(a.opt("-o")) {
        Some(o) => PathBuf::from(o),
        None => with_suffix_cnut(&b.source),
    };
    let out_abs = if out_rel.is_absolute() { out_rel.clone() } else { root.join(&out_rel) };
    if let Some(parent) = out_abs.parent() {
        lt::mkdirs(parent)?;
    }
    lt::write(&out_abs, &data)?;
    if b.json {
        let mut v = Py::dict();
        v.set("ok", true).set("tier", info.tier).set("bytes", data.len()).set("output", lt::pstr(&out_rel));
        info.fields(&mut v);
        return Ok(print_json(&v));
    }
    let mut o = format!("{} build: {} bytes -> {}\n", info.tier, data.len(), lt::pstr(&out_rel));
    if info.tier == "source" {
        o += &format!("  {} functions reused, {} compiled\n", info.reused.unwrap_or(0), info.compiled.unwrap_or(0));
    }
    Ok(o)
}

fn cmd_pack(root: &Path, a: &lt::Args) -> R<String> {
    let b = build_args(a)?;
    let text = match read_source_text(root, &b.source) {
        Ok(t) => t,
        Err(e) if e == "\u{0}utf-8" => return Err(Exit::Err("UnicodeDecodeError: 'utf-8' codec can't decode the source".into())),
        Err(e) => {
            let msg = format!("cannot read {}: {e}", lt::pstr(Path::new(&b.source)));
            let o = if b.json { errors_json(&[msg], None) } else { format!("error: {msg}\n") };
            return Err(Exit::Code(o, 2));
        }
    };
    let mod_dir = a.opt("--mod").map(|m| lt::abs(root, m)).unwrap_or_else(|| root.join("mod"));
    let fail = |e: BuildError| -> Exit {
        if e.exc.is_some() {
            return exc_exit(e);
        }
        let o = if b.json { errors_json(&[e.text()], Some(&b.tier)) } else { format!("error: {}\n", e.text()) };
        Exit::Code(o, 1)
    };
    let (orig, _, _) = area_paths(root, &b.area).map_err(fail)?;
    let original = std::fs::read(&orig).map_err(|e| Exit::Err(lt::os_error(&e, &orig)))?;
    let (data, info) = build_text(&text, Some(&original), &b.tier, !b.no_reuse).map_err(fail)?;
    let staged = save_to_mod(root, &data, &b.area, &mod_dir).map_err(fail)?;
    if b.json {
        let mut v = Py::dict();
        v.set("ok", true).set("bytes", data.len());
        info.fields(&mut v);
        if let Py::Dict(items) = staged {
            for (k, x) in items {
                v.set(&k, x);
            }
        }
        return Ok(print_json(&v));
    }
    let g = |k: &str| staged.get(k).map(py_str).unwrap_or_default();
    Ok(format!("{} build: {} bytes\nstaged {}:{} -> {}\n", info.tier, data.len(), g("pack"), g("member"), g("mod_file")))
}

fn cmd_verify(root: &Path, a: &lt::Args) -> R<String> {
    let limit = a.int("--limit")?.map(|n| n.max(0) as usize);
    let report = verify(root, limit);
    let out_rel = a.opt("--report").map(PathBuf::from);
    let out = out_rel.as_ref().map(|p| lt::abs(root, &p.to_string_lossy())).unwrap_or_else(|| root.join("audit").join("SCRIPT_BUILD.md"));
    let shown = out_rel.clone().unwrap_or_else(|| out.clone());
    if let Some(parent) = out.parent() {
        lt::mkdirs(parent)?;
    }
    lt::write_text(&out, &verify_markdown(&report))?;
    let n = report.rows.len();
    let mut o = format!("scripts: {n}\n");
    o += &format!("  assembly identical:      {}/{n}\n", report.ok(|x| x.asm));
    o += &format!("  source parses/compiles:  {}/{n}\n", report.ok(|x| x.source));
    o += &format!("  source byte-identical:   {}/{n}\n", report.ok(|x| x.identical));
    o += &format!("  unchanged reuse exact:   {}/{n}\n", report.ok(|x| x.reuse));
    o += &format!("  source semantic roundtrip:{}/{n}\n", report.ok(|x| x.semantic));
    o += &format!("  report: {}\n", lt::pstr(&shown));
    let failures = report.failures().len();
    if failures > 0 {
        o += &format!("  {failures} scripts need attention (see the report)\n");
        return Err(Exit::Code(o, 1));
    }
    Ok(o)
}

fn cmd_index(root: &Path, a: &lt::Args) -> R<String> {
    let out_rel = a.opt("--out").map(PathBuf::from);
    let out = out_rel.as_ref().map(|p| lt::abs(root, &p.to_string_lossy())).unwrap_or_else(|| root.join("game_assets").join("scripts").join("script_index.json"));
    let shown = out_rel.unwrap_or_else(|| out.clone());
    let index = build_index(root, &out).map_err(|e| Exit::Err(e.to_string()))?;
    let len = |k: &str| match index.get(k) {
        Some(Py::Dict(d)) => d.len(),
        _ => 0,
    };
    let num = |k: &str| index.get(k).map(py_str).unwrap_or_default();
    Ok(format!(
        "indexed {} areas, {} functions, {} native calls, {} called names -> {}\n",
        num("areas"),
        num("functions"),
        len("natives"),
        len("xrefs"),
        lt::pstr(&shown)
    ))
}

/// `python tools/script_build.py <args>`: what it prints, or how it ended.
pub fn cmd(root: &Path, args: &[String]) -> R<String> {
    let a = lt::Args::parse(
        args,
        &[("--area", 1), ("--tier", 1), ("-o", 1), ("--output", 1), ("--mod", 1), ("--limit", 1), ("--report", 1), ("--out", 1)],
        &["--no-reuse", "--json"],
    )?;
    let sub = a.choice(0, "command", &["compile", "pack", "verify", "index"])?;
    match sub.as_str() {
        "compile" => cmd_compile(root, &a),
        "pack" => cmd_pack(root, &a),
        "verify" => cmd_verify(root, &a),
        _ => cmd_index(root, &a),
    }
}

/// The editor's build: (`ok`, the JSON line `--json` prints) without a subprocess.
pub fn editor_build(root: &Path, source_file: &Path, area: &str, tier: &str, stage: bool) -> String {
    let mut args = vec![if stage { "pack" } else { "compile" }.to_string(), source_file.to_string_lossy().into_owned(), "--area".into(), area.into(), "--tier".into(), tier.into(), "--json".into()];
    if stage {
        args.push("--mod".into());
        args.push(root.join("mod").to_string_lossy().into_owned());
    }
    match cmd(root, &args) {
        Ok(s) => s,
        Err(Exit::Code(s, _)) => s,
        Err(Exit::Err(e)) | Err(Exit::Sys(e)) | Err(Exit::Usage(e)) => errors_json(&[e], Some(tier)),
    }
}

// ---------------------------------------------------------------------------------------------- parity dump (developer)

fn sha_or_err(r: &B<(Vec<u8>, BuildInfo)>) -> Py {
    use sha2::{Digest, Sha256};
    match r {
        Ok((d, _)) => Py::Str(Sha256::digest(d).iter().map(|b| format!("{b:02x}")).collect()),
        Err(e) => Py::Str(format!("ERR {}: {}", e.type_name(), e.text())),
    }
}

fn report_rows(r: &B<(Vec<u8>, BuildInfo)>) -> Py {
    let Ok((_, info)) = r else { return Py::Null };
    if info.tier == "asm" {
        return Py::Null; // the listing build has no functions_report
    }
    let rows: Vec<Py> = info
        .report
        .iter()
        .map(|f| {
            Py::List(vec![
                Py::Str(f.function.clone()),
                f.name.clone().map(Py::Str).unwrap_or(Py::Null),
                Py::Bool(f.reused),
                Py::Int(f.instructions as i64),
                Py::Int(f.children as i64),
                Py::Int(f.children_reused as i64),
            ])
        })
        .collect();
    Py::List(rows)
}

/// Per script: the verify row, sha256 of every build (or its error) and, from `extra/{mut,cut}/<area>.nut`,
/// an edited source built with reuse and a broken one (tools/parity_scripts.py writes the same from Python).
pub fn parity_dump(root: &Path, extra: Option<&Path>, only: Option<&[String]>) -> Py {
    use rayon::prelude::*;
    let mut paths = script_paths(root);
    if let Some(only) = only {
        paths.retain(|p| p.parent().and_then(|d| d.file_name()).is_some_and(|n| only.iter().any(|o| n.to_string_lossy() == *o)));
    }
    let rows: Vec<(String, Py)> = paths
        .par_iter()
        .map(|p| {
            let v = verify_one(p);
            let mut o = Py::dict();
            o.set("asm", v.asm).set("source", v.source).set("identical", v.identical).set("reuse", v.reuse).set("semantic", v.semantic);
            o.set("bytes", v.bytes).set("error", v.error.clone().map(Py::Str).unwrap_or(Py::Null));
            let data = std::fs::read(p).unwrap_or_default();
            let rel = format!("script/{}", v.area);
            if let Ok(f) = cnut::parse(&data)
                && let Ok(listing) = cnut::disasm(&f, "") {
                    o.set("asm_sha", sha_or_err(&assembly_build(&listing)));
                }
            if let Ok((src, _)) = crate::squirrel::decompile_bytes(&data, &rel) {
                o.set("full_sha", sha_or_err(&source_build(&src, Some(&data), false)));
                let r = source_build(&src, Some(&data), true);
                o.set("reuse_sha", sha_or_err(&r)).set("reuse_report", report_rows(&r));
            }
            if let Some(x) = extra {
                for kind in ["mut", "cut", "asm_edit"] {
                    let f = x.join(kind).join(format!("{}.nut", v.area));
                    if let Ok(t) = std::fs::read(&f) {
                        let text = read_text_universal(&t);
                        let r = build_text(&text, Some(&data), "auto", true);
                        o.set(&format!("{kind}_sha"), sha_or_err(&r)).set(&format!("{kind}_report"), report_rows(&r));
                        let r = build_text(&text, Some(&data), "auto", false);
                        o.set(&format!("{kind}_full_sha"), sha_or_err(&r));
                    }
                }
            }
            (v.area, o)
        })
        .collect();
    let mut out = Py::dict();
    for (a, o) in rows {
        out.set(&a, o);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile(src: &str) -> Func {
        let m = parse_source(src).unwrap();
        let mut rep = vec![];
        compile_function(&m, None, None, false, &mut rep, "main").unwrap().0
    }

    #[test]
    fn lexes_operators_longest_first() {
        let t = lex("a >>>= 1; b<-2").unwrap();
        let ops: Vec<&str> = t.iter().filter(|t| t.kind == Kind::Op).map(|t| t.s()).collect();
        assert_eq!(ops, [">>>=", ";", "<-"]);
    }

    #[test]
    fn errors_carry_lines() {
        let e = parse_source("local x = 1;\nlocal = 2;").unwrap_err();
        assert_eq!(e.text(), "line 2: expected an identifier, found '='");
        let e = parse_source("x = \"abc\n").unwrap_err();
        assert_eq!(e.text(), "line 1: unterminated string literal");
    }

    #[test]
    fn discarded_call_result_uses_a_real_register() {
        let f = compile("Foo(1);");
        let call = f.instructions.iter().find(|i| i.op == op("CALL")).unwrap();
        assert_ne!(call.arg0, 0xFF);
        assert!(validate_nut(&f).is_empty());
    }

    #[test]
    fn locals_and_loops_validate() {
        let f = compile("local s = 0;\nfor (local i = 0; i < 3; i++) { s += i; if (s > 2) break; }\nswitch (s) { case 1: s = 2; break; default: s = 0; }\nreturn s;");
        assert!(validate_nut(&f).is_empty(), "{:?}", validate_nut(&f));
        assert_eq!(f.localvarinfos.iter().map(|l| l.0.value_str()).collect::<Vec<_>>(), ["this", "s", "i"]);
    }

    #[test]
    fn semantic_key_folds_this_member() {
        let a = parse_source("this.x = 1;").unwrap();
        let b = parse_source("x = 1;").unwrap();
        assert_ne!(key_f(&a), key_f(&b));
        assert_eq!(semantic_key(&a), semantic_key(&b));
    }

    #[test]
    fn listing_detection() {
        assert!(looks_like_listing("function 'x'() {\n  [   0] LOADINT 1 2 0 0\n}"));
        assert!(!looks_like_listing("local a = [1];"));
    }

    #[test]
    fn readable_area_names() {
        assert_eq!(describe_area("c_010_2").1, "Cutscene_Chapter_c_010_2");
        assert_eq!(describe_area("a_010_cs_03").1, "Cobblestone_Prologue_Departure_Cutscene_03");
        assert_eq!(describe_area("b001_x").1, "Boss_TrickyDevil_x");
        assert_eq!(describe_area("f123c").0, "Fields");
    }
}

/// Port of tests/test_script_build.py: the mechanics on real scripts (skipped without extracted game data).
#[cfg(test)]
mod game_tests {
    use super::*;

    fn root() -> PathBuf {
        crate::paths::project_root(None)
    }

    fn load_area(area: &str) -> Option<(Vec<u8>, String)> {
        let data = std::fs::read(cnut_dir(&root()).join(area).join("script.cnut")).ok()?;
        let (src, _) = crate::squirrel::decompile_bytes(&data, area).ok()?;
        Some((data, src))
    }

    fn by_name(info: &BuildInfo) -> HashMap<String, bool> {
        info.report.iter().filter_map(|r| r.name.clone().map(|n| (n, r.reused))).collect()
    }

    fn find<'a>(f: &'a Func, name: &str) -> Option<&'a Func> {
        if f.name.ty == OT_STRING && f.name.value_str() == name {
            return Some(f);
        }
        f.functions.iter().find_map(|g| find(g, name))
    }

    fn find_mut<'a>(f: &'a mut Func, name: &str) -> Option<&'a mut Func> {
        if f.name.ty == OT_STRING && f.name.value_str() == name {
            return Some(f);
        }
        f.functions.iter_mut().find_map(|g| find_mut(g, name))
    }

    #[test]
    fn listing_round_trips_and_edits_reach_the_bytecode() {
        let Some((a000, a000_src)) = load_area("a_000") else { return };
        for area in ["a000_area", "a_000", "common"] {
            let (data, _) = load_area(area).unwrap();
            let listing = cnut::disasm(&cnut::parse(&data).unwrap(), "").unwrap();
            let (rebuilt, info) = assembly_build(&listing).unwrap();
            assert_eq!(info.tier, "asm");
            assert_eq!(rebuilt, data, "{area}");
            assert!(looks_like_listing(&listing));
        }
        assert!(!looks_like_listing(&a000_src));
        let listing = cnut::disasm(&cnut::parse(&a000).unwrap(), "").unwrap();
        let needle = "[   0] LOADINT      1    255   0   0";
        assert!(listing.contains(needle));
        let (data, _) = assembly_build(&listing.replacen(needle, "[   0] LOADINT      1      7   0   0", 1)).unwrap();
        assert_ne!(data, a000);
        assert!(crate::squirrel::decompile_bytes(&data, "a_000").unwrap().0.contains("return 7;"));
        let (data, info) = build_text(&listing, Some(&a000), "auto", true).unwrap();
        assert_eq!((info.tier, data), ("asm", a000));
    }

    #[test]
    fn source_level_reuse_and_edits() {
        let Some((data, src)) = load_area("a000_area") else { return };
        let (rebuilt, info) = source_build(&src, Some(&data), true).unwrap();
        assert_eq!(rebuilt, data, "an unchanged script must not change a single byte");
        assert!(info.reused.unwrap() > 0);
        assert_eq!(info.compiled, Some(0));
        // every function compiled: not byte-exact with retail, but the same program
        let (full, info) = source_build(&src, Some(&data), false).unwrap();
        assert!(info.compiled.unwrap() > 0);
        assert_ne!(full, data);
        assert_eq!(cnut::build(&cnut::parse(&full).unwrap()), full);
        let back = crate::squirrel::decompile_bytes(&full, "a000_area").unwrap().0;
        assert_eq!(semantic_key(&parse_source(&back).unwrap()), semantic_key(&parse_source(&src).unwrap()));
        let broken = src.replacen("function StartEvent(func) {", "function StartEvent(func) {{", 1);
        assert!(source_build(&broken, Some(&data), true).unwrap_err().line != 0);

        let (a000, a000_src) = load_area("a_000").unwrap();
        let edited = a000_src.replacen("return 255;", "return 7;", 1);
        assert_ne!(edited, a000_src);
        let (out, info) = source_build(&edited, Some(&a000), true).unwrap();
        assert_ne!(out, a000);
        let names = by_name(&info);
        assert!(!names["OnSelectRuraPattern"]);
        assert!(names["OnSelectRiremitoUsable"]);
        assert!(info.reused.unwrap() >= 5);
        let back = crate::squirrel::decompile_bytes(&out, "a_000").unwrap().0;
        assert!(back.contains("return 7;") && !back.contains("return 255;"));

        let edited = a000_src.replacen("function OnPreSetupLevel() {}", "function OnPreSetupLevel() {\n        SQCommand(99);\n    }", 1);
        assert_ne!(edited, a000_src);
        let (out, info) = source_build(&edited, Some(&a000), true).unwrap();
        let names = by_name(&info);
        assert!(!names["OnPreSetupLevel"] && names["OnSelectRuraPattern"]);
        assert!(crate::squirrel::decompile_bytes(&out, "a_000").unwrap().0.contains("SQCommand(99);"));
    }

    #[test]
    fn pack_staging_writes_a_valid_mod_pack() {
        let Some((a000, a000_src)) = load_area("a_000") else { return };
        let tmp = std::env::temp_dir().join(format!("rp3e_stage_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let edited = a000_src.replacen("return 255;", "return 3;", 1);
        let (data, _) = source_build(&edited, Some(&a000), true).unwrap();
        let info = save_to_mod(&root(), &data, "a_000", &tmp).unwrap();
        let staged = tmp.join("romfs").join("script").join("a_000.pack");
        let pk = crate::pack::Pack::parse(&std::fs::read(&staged).unwrap()).unwrap();
        let e = pk.entries.iter().find(|e| e.name == "script.cnut").unwrap();
        assert_eq!(&pk.raw[e.payload_offset..e.payload_offset + e.size], &data[..]);
        assert_eq!(info.get("member").and_then(Py::as_str), Some("script.cnut"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn scan_finds_functions_natives_and_calls() {
        let p = root().join("game_assets/scripts/packs/script/a000_area/script.decompiled.nut");
        let Ok(b) = std::fs::read(p) else { return };
        let natives: HashSet<String> = ["RegistThread", "RegistSubThread"].iter().map(|s| s.to_string()).collect();
        let (funcs, used, calls) = scan_decompiled(&read_text_universal(&b), &natives);
        assert!(funcs.iter().any(|f| f.get("name").and_then(Py::as_str) == Some("StartEvent")));
        assert_eq!(used, ["RegistSubThread", "RegistThread"]);
        let se = calls.iter().find(|(n, _)| n == "StartEvent").unwrap();
        assert!(se.1.iter().any(|n| n == "RegistThread"));
    }

    fn scene_load_edit(src: &str) -> String {
        let old = "    function OnBeginScene() {\n        if (IsSetupLocationCS()) {\n            StartEvent(LocationCS2Way);\n        }\n    }\n";
        let new = "    function X3SceneEvent() {\n        BookIDMessageSetup(26);\n        MessageLoop(-1);\n    }\n    function OnBeginScene() {\n        StartEvent(X3SceneEvent);\n        if (IsSetupLocationCS()) {\n            StartEvent(LocationCS2Way);\n        }\n    }\n";
        let edited = src.replacen(old, new, 1);
        assert_ne!(edited, src, "the b011 source layout changed; update the edit");
        edited
    }

    #[test]
    fn frame_rules_on_the_scene_load_edit() {
        let Some((data, src)) = load_area("b011") else { return };
        assert!(validate_nut(&cnut::parse(&data).unwrap()).is_empty(), "retail is clean");
        let (out, info) = source_build(&scene_load_edit(&src), Some(&data), true).unwrap();
        let mut func = cnut::parse(&out).unwrap();
        assert!(validate_nut(&func).is_empty());
        let names = by_name(&info);
        assert!(!names["OnBeginScene"] && !names["X3SceneEvent"]);
        assert!(names["OnPreSetupLevel"] && names["TrgRCommand"] && names["LocationCS2Way"]);
        assert!(info.compiled.unwrap() <= 4);
        let event = find(&func, "X3SceneEvent").unwrap();
        let calls: Vec<&Insn> = event.instructions.iter().filter(|i| i.op == op("CALL")).collect();
        assert_eq!(calls.len(), 2);
        for i in &calls {
            assert_ne!(i.arg0, 0xFF);
            assert!((i.arg0 as u32) < event.stacksize);
        }
        assert_eq!(calls[0].arg0, 1, "the first free temporary after `this` is register 1");
        assert!(calls[0].arg0 as i32 <= calls[0].arg1);
        // a discarded result in register 255 is refused
        let ev = find_mut(&mut func, "X3SceneEvent").unwrap();
        ev.instructions.iter_mut().find(|i| i.op == op("CALL")).unwrap().arg0 = 0xFF;
        let problems = validate_nut(&func);
        assert!(problems[0].contains("0xFF"));
        let e = require_valid(&func, "source").unwrap_err().text();
        assert!(e.contains("refusing") && e.contains("script.nut"));
        // a register past the frame is reported
        let mut func = cnut::parse(&data).unwrap();
        let ev = find_mut(&mut func, "IE_Z_M01_TAIJU").unwrap();
        let stack = ev.stacksize as u8;
        ev.instructions.iter_mut().find(|i| i.op == op("PREPCALLK")).unwrap().arg2 = stack;
        assert!(validate_nut(&func).iter().any(|p| p.contains("PREPCALLK")));
    }

    #[test]
    fn or_chains_round_trip() {
        let Some((data, src)) = load_area("b009") else { return };
        let (rebuilt, _) = source_build(&src, Some(&data), false).unwrap();
        let back = crate::squirrel::decompile_bytes(&rebuilt, "b009").unwrap().0;
        assert!(!back.contains("ASM FALLBACK"));
        assert_eq!(semantic_key(&parse_source(&back).unwrap()), semantic_key(&parse_source(&src).unwrap()));
    }
}
