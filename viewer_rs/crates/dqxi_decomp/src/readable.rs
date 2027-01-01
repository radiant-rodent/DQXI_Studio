//! From the decompiler's text to something one can read: names of functions, fields, globals and variables, plain
//! types, and a comment that says what the function does. Works on pieces of the text, never on its letters.

use std::collections::{HashMap, HashSet};

use crate::align;
use crate::names::{Info, Names, text_hash};
use crate::program::{BASE, TEXT_END, word};
use crate::token::{Kind, Token, number, split};

/// The parts of the program, for telling a value from an address.

const RODATA: std::ops::Range<u32> = 0x0072_5000..0x0079_aa18;
const DATA: std::ops::Range<u32> = 0x0079_b000..0x0083_9bc0;

fn plain_type(t: &str) -> Option<&'static str> {
    Some(match t {
        "undefined8" | "ulonglong" | "qword" => "u64",
        "longlong" => "s64",
        "undefined4" | "uint" | "dword" => "u32",
        "undefined2" | "ushort" | "word" => "u16",
        "undefined1" | "undefined" | "byte" => "u8",
        "sbyte" => "s8",
        "short" => "s16",
        _ => return None,
    })
}

fn size_of(t: &str) -> u32 {
    match t {
        "undefined8" | "ulonglong" | "longlong" | "double" | "u64" | "s64" | "f64" => 8,
        "undefined4" | "uint" | "int" | "float" | "u32" | "s32" | "f32" | "wchar32" => 4,
        "undefined2" | "ushort" | "short" | "u16" | "s16" | "wchar16" => 2,
        "undefined3" | "int3" | "uint3" => 3,
        "undefined5" => 5,
        "undefined6" => 6,
        "undefined7" => 7,
        _ => 1,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    At(u32),
    Name(String),
}

/// `base->a->b`: something reached through fields.
#[derive(Clone, Debug, PartialEq)]
struct Chain {
    base: String,
    /// the base is a thing itself, not a pointer to it: `g_thing.a`
    thing: bool,
    path: Vec<Step>,
    /// bytes that `+ 1` moves it
    unit: u32,
    /// C type, when the base is a global
    kind: String,
}

#[derive(Clone, Debug)]
enum Piece {
    Plain(Token),
    Chain(String, Chain),
}

impl Piece {
    fn is(&self, s: &str) -> bool {
        matches!(self, Piece::Plain(t) if t.text == s)
    }
    fn word(&self) -> Option<&str> {
        match self {
            Piece::Plain(t) if t.kind == Kind::Word => Some(&t.text),
            _ => None,
        }
    }
    fn gap(&self) -> &str {
        match self {
            Piece::Plain(t) => &t.gap,
            Piece::Chain(g, _) => g,
        }
    }
    fn set_gap(&mut self, to: String) {
        match self {
            Piece::Plain(t) => t.gap = to,
            Piece::Chain(g, _) => *g = to,
        }
    }
    fn plain(gap: &str, text: impl Into<String>, kind: Kind) -> Piece {
        Piece::Plain(Token { gap: gap.into(), text: text.into(), kind })
    }
}

#[derive(Clone, Debug)]
struct Var {
    kind: String,
    stars: usize,
    array: bool,
}

impl Var {
    fn unit(&self) -> u32 {
        match self.stars + usize::from(self.array) {
            0 => 1,
            1 => size_of(&self.kind),
            _ => 4,
        }
    }
}

/// One function to be written out.
pub struct Source<'a> {
    pub at: u32,
    /// what the decompiler said
    pub text: &'a str,
    /// its text for the unchanged game, when a mod changed the function
    pub retail: Option<&'a str>,
    pub code: &'a [u8],
    /// a mod has something else here, so nothing that is known about the game's function is true
    pub foreign: bool,
}

/// "void Foo(Thing* self, u32 id)" -> "void ", ["Thing* self", "u32 id"]
fn signature(s: &str) -> Option<(&str, Vec<&str>)> {
    let open = s.find('(')?;
    let name = s[..open].rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_').map_or(0, |i| i + 1);
    let inside = s[open + 1..].trim_end().strip_suffix(')')?;
    let (mut depth, mut from, mut out) = (0, 0, Vec::new());
    for (i, c) in inside.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(inside[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(inside[from..].trim());
    out.retain(|p| !p.is_empty() && *p != "void");
    Some((&s[..name], out))
}

/// Type and name of a parameter; no name when it has none.
fn parameter(p: &str) -> (String, Option<String>) {
    if let Some(i) = p.find("(*") {
        let name: String = p[i + 2..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        return (p.into(), Some(name).filter(|n| !n.is_empty()));
    }
    let start = p.strip_suffix(']').and_then(|s| Some(s.rsplit_once('[')?.0)).unwrap_or(p).trim_end();
    let i = start.rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_').map_or(0, |i| i + 1);
    let general = start[i..].strip_prefix("param_").is_some_and(|n| n.parse::<u32>().is_ok());
    if i == 0 || start[..i].trim().is_empty() { (p.into(), None) } else if general { (start[..i].trim().into(), None) } else { (start[..i].trim().into(), Some(start[i..].into())) }
}

/// "undefined4 *" -> "u32 *", always with one space before the stars
fn plain_types(s: &str) -> String {
    let mut out = String::new();
    for t in split(s) {
        let first_star = t.text == "*" && !out.ends_with(['*', '(', ' ']);
        out += if first_star { " " } else if t.text == "*" { "" } else { &t.gap };
        out += plain_type(&t.text).unwrap_or(&t.text);
    }
    out.trim().to_string()
}

/// "GetActorID" -> "actorId"
fn as_variable(name: &str) -> String {
    // what comes back stands behind "Get"
    let name = name.split_once("_Get").map(|p| p.1).or_else(|| name.strip_prefix("Get")).filter(|r| r.len() > 2 && !r.starts_with('_')).unwrap_or(name);
    let mut out = String::new();
    let mut up = false;
    for c in name.trim_start_matches('_').chars() {
        if c == '_' {
            up = true;
        } else {
            out.push(if up { c.to_ascii_uppercase() } else { c });
            up = false;
        }
    }
    let mut c = out.chars();
    let first = c.next().map(|f| f.to_ascii_lowercase()).into_iter().chain(c).collect::<String>();
    first.strip_suffix("ID").map_or(first.clone(), |s| format!("{s}Id"))
}

fn is_keyword(s: &str) -> bool {
    matches!(s, "auto" | "break" | "case" | "char" | "const" | "continue" | "default" | "do" | "double" | "else" | "enum" | "extern" | "float" | "for" | "goto" | "if" | "inline" | "int" | "long" | "register" | "return" | "short" | "signed" | "sizeof" | "static" | "struct" | "switch" | "typedef" | "union" | "unsigned" | "void" | "volatile" | "while" | "bool" | "code")
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && !s.as_bytes()[0].is_ascii_digit() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') && !is_keyword(s)
}

/// `iVar12`: a name the decompiler made up.
fn is_temporary(s: &str) -> bool {
    s.split_once("Var").is_some_and(|(a, b)| !a.is_empty() && a.len() < 8 && a.bytes().all(|c| c.is_ascii_lowercase()) && !b.is_empty() && b.bytes().all(|c| c.is_ascii_digit()))
}

/// The address in `DAT_0012abcd` or `puRam0012abcd`, and the letters that tell its type.
fn data_place(s: &str) -> Option<(u32, &str)> {
    let at = s.len().checked_sub(8)?;
    let (head, hex) = s.split_at_checked(at)?;
    let kind = head.strip_suffix("Ram").or_else(|| head.trim_start_matches('_').strip_suffix("DAT_"))?;
    (kind.len() < 8).then_some((u32::from_str_radix(hex, 16).ok()?, kind))
}

/// Text at an address, when it can only be that.
fn ascii(code: &[u8], at: u32) -> Option<String> {
    if !RODATA.contains(&at) && !(0x0079_b000..BASE + code.len() as u32).contains(&at) {
        return None;
    }
    let b = code.get((at - BASE) as usize..)?;
    let n = b.iter().take(80).position(|c| *c == 0)?;
    let fine = |c: &u8| (0x20..0x7f).contains(c) || *c == b'\n';
    let letters = b[..n].iter().filter(|c| c.is_ascii_alphanumeric() || **c == b' ').count();
    (n >= 4 && b[..n].iter().all(fine) && letters * 4 >= n * 3).then(|| String::from_utf8_lossy(&b[..n]).replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))
}

struct Pass<'a> {
    names: &'a Names,
    at: u32,
    info: Option<&'a Info>,
    code: &'a [u8],
    p: Vec<Piece>,
    vars: HashMap<String, Var>,
    /// variable -> class
    classes: HashMap<String, String>,
}

/// The whole text, ready to be shown.
pub fn write(names: &Names, s: &Source) -> String {
    let info = names.functions.get(&s.at).filter(|_| !s.foreign);
    let mut out = if s.foreign { format!("/* Code that the mod brought along, at 0x{:08X} */", s.at) } else { comment(names, s.at, info) };
    if s.text.contains("/* ERROR") || !s.text.contains('{') {
        out += &format!("\n/* This function could not be written as C: {} */\n", s.text.trim().trim_start_matches("/* ERROR").trim_end_matches("*/").trim());
        return out;
    }
    let p = split(s.text).into_iter().map(Piece::Plain).collect();
    let mut w = Pass { names, at: s.at, info, code: s.code, p, vars: HashMap::new(), classes: HashMap::new() };
    // the names that people gave the variables of this very text, or of the text before the mod
    let mut locals: HashMap<String, String> = HashMap::new();
    if let Some(l) = names.locals.get(&s.at).filter(|_| !s.foreign) {
        let of = |v: &str| l.names.iter().find(|(a, _)| a == v).map(|(_, b)| b.clone());
        if text_hash(s.text) == l.text {
            locals = l.names.iter().cloned().collect();
        } else if let Some(old) = s.retail.filter(|r| text_hash(r) == l.text) {
            locals = align::same(old, s.text).into_iter().filter_map(|(new, old)| Some((new, of(&old)?))).collect();
        }
    }
    w.read_variables();
    w.comments();
    w.data();
    w.functions();
    w.fields();
    w.name_fields();
    w.addresses();
    w.name_fields();
    let head = w.head(&locals);
    w.rename(head.1);
    w.rename(locals);
    w.temporaries();
    w.types();
    out += "\n";
    out += &head.0;
    out += "\n";
    let body: String = w.text();
    out += body.find('{').map_or(&body[..], |i| &body[i..]).trim_end();
    out += "\n";
    out
}

/// What is known about a function, as the comment above it.
pub fn comment(names: &Names, at: u32, info: Option<&Info>) -> String {
    let name = names.function(at);
    let mut out = String::from("/*\n");
    let mut add = |s: &str| {
        // no comment end inside of the comment
        let s = s.replace("*/", "* /");
        let mut line = String::from(" *");
        for w in s.split_whitespace() {
            if line.len() + w.len() > 108 && line.len() > 2 {
                out.push_str(&line);
                out.push('\n');
                line = " *".into();
            }
            line.push(' ');
            line.push_str(w);
        }
        out.push_str(&line);
        out.push('\n');
    };
    match info.filter(|i| i.is_named()) {
        Some(i) => {
            add(&format!("{name} - {}", if i.summary.is_empty() { "nobody has written down yet what it does" } else { &i.summary }));
            add("");
            add(&format!("Address: 0x{at:08X}"));
            add(&format!("Certainty: {:.0}%", i.confidence * 100.0));
            if !i.evidence.is_empty() {
                add(&format!("Evidence: {}", i.evidence));
            }
        }
        None => {
            add(&format!("{name} - this function has no name yet."));
            if let Some(i) = info.filter(|i| !i.summary.is_empty()) {
                add("");
                add(&i.summary);
            }
        }
    }
    out + " */"
}

impl Pass<'_> {
    fn text(&self) -> String {
        let mut out = String::new();
        for p in &self.p {
            out += p.gap();
            match p {
                Piece::Plain(t) => out += &t.text,
                Piece::Chain(_, c) => out += &self.chain(c),
            }
        }
        out
    }

    fn chain(&self, c: &Chain) -> String {
        let mut s = c.base.clone();
        if c.thing && c.path.is_empty() {
            return format!("&{s}");
        }
        for (i, step) in c.path.iter().enumerate() {
            s += if i == 0 && c.thing { "." } else { "->" };
            match step {
                Step::At(n) => s += &format!("f_{n:x}"),
                Step::Name(n) => s += n,
            }
        }
        s
    }

    fn read_variables(&mut self) {
        let declared = align::variables(&self.text());
        // "type *name" or "type name": the first place with a name is its declaration
        for i in 1..self.p.len() {
            let Some(v) = self.p[i].word().filter(|v| declared.contains(*v) && !self.vars.contains_key(*v)) else { continue };
            let mut j = i - 1;
            let mut stars = 0;
            while j > 0 && self.p[j].is("*") {
                stars += 1;
                j -= 1;
            }
            let Some(kind) = self.p[j].word() else { continue };
            let var = Var { kind: kind.into(), stars, array: self.p.get(i + 1).is_some_and(|t| t.is("[")) };
            self.vars.insert(v.to_string(), var);
        }
        let Some(info) = self.info else { return };
        if let Some(c) = info.class.as_ref().filter(|c| self.names.classes.contains_key(*c)) {
            self.classes.insert("param_1".into(), c.clone());
        }
        for (i, p) in signature(&info.signature).map(|s| s.1).unwrap_or_default().iter().enumerate() {
            if let Some(c) = self.class_of_type(&parameter(p).0) {
                self.classes.entry(format!("param_{}", i + 1)).or_insert(c);
            }
        }
    }

    /// "Thing*" -> the class with that C name
    fn class_of_type(&self, t: &str) -> Option<String> {
        self.names.kinds.get(t.trim().strip_suffix('*')?.trim().trim_start_matches("const ").trim_start_matches("struct ")).cloned()
    }

    /// Remarks of the decompiler that say something else than what is so.
    fn comments(&mut self) {
        let code = self.code;
        let mut i = 0;
        while i < self.p.len() {
            if let Piece::Plain(t) = &mut self.p[i] && t.kind == Kind::Comment {
                if let Some(at) = t.text.split("jumptable at 0x").nth(1).and_then(|s| u32::from_str_radix(s.get(..8)?, 16).ok()) {
                    // "bx r3", "mov pc, r3", "ldr pc, [r3, #8]"
                    let w = word(code, at & !3);
                    let call = w & 0x0fff_fff0 == 0x012f_ff10 || w & 0x0fff_fff0 == 0x01a0_f000 || (w & 0x0e50_f000 == 0x0410_f000 && w >> 16 & 15 != 15);
                    if call {
                        t.text = "/* a call through a pointer, as the last thing */".into();
                        if matches!(self.p.get(i + 1), Some(Piece::Plain(t)) if t.text.contains("Treating indirect jump as call")) {
                            self.p.remove(i + 1);
                        }
                    }
                } else if t.text.contains("Globals starting with '_'") || t.text.contains("Unknown calling convention") {
                    self.p.remove(i);
                    continue;
                }
            }
            i += 1;
        }
    }

    /// Values that the program loads from between its functions, and globals.
    fn data(&mut self) {
        let mut i = 0;
        while i < self.p.len() {
            let Some((at, kind)) = self.p[i].word().and_then(data_place) else {
                i += 1;
                continue;
            };
            let kind = kind.to_string();
            let gap = self.p[i].gap().to_string();
            let taken = i > 0 && self.p[i - 1].is("&");
            if (BASE..TEXT_END).contains(&at) && at % 4 == 0 && !taken && !matches!(kind.as_str(), "s" | "c" | "b") {
                let v = word(self.code, at);
                // "*puRam" and "*(int *)iRam" are the thing at that address
                let mut from = i;
                let mut unit = if kind.len() > 1 && kind.starts_with('p') { if kind.starts_with("pp") { 4 } else { 1 } } else { 0 };
                let mut deref = unit > 0 && i > 0 && self.p[i - 1].is("*") && self.is_deref(i - 1);
                if deref {
                    from = i - 1;
                } else if let Some((star, u)) = self.cast_before(i) {
                    (from, unit, deref) = (star, u, true);
                }
                if DATA.contains(&v) || RODATA.contains(&v) {
                    let g = self.names.globals.get(&v);
                    if !deref && g.is_none_or(|g| g.kind.starts_with("char[")) && let Some(t) = ascii(self.code, v) {
                        self.p[i] = Piece::plain(&gap, format!("\"{t}\""), Kind::Quoted);
                        i += 1;
                        continue;
                    }
                    let (base, array, kind) = g.map_or_else(|| (format!("g_{v:08x}"), false, String::new()), |g| (g.name.clone(), g.array, g.kind.clone()));
                    let gap = self.p[from].gap().to_string();
                    // the elements of an array follow its name
                    let thing = !deref && !array;
                    let elements = !deref && self.p.get(i + 1).is_some_and(|t| t.is("["));
                    let step = if deref { unit } else { self.unit_of(&self.p[i].word().unwrap_or("")[..]) };
                    let new = if elements && thing {
                        vec![Piece::plain(&gap, "(", Kind::Sign), Piece::plain("", "&", Kind::Sign), Piece::plain("", base, Kind::Word), Piece::plain("", ")", Kind::Sign)]
                    } else {
                        vec![Piece::Chain(gap, Chain { base, thing, path: Vec::new(), unit: step, kind })]
                    };
                    let n = new.len();
                    self.p.splice(from..=i, new);
                    i = from + n;
                    continue;
                }
                // round numbers such as 0x100000 are more likely numbers
                let f = Some(v & !1).filter(|a| v.count_ones() > 3 && self.names.functions.contains_key(a)).map(|a| self.names.function(a));
                let text = match f {
                    Some(f) => f,
                    _ if kind == "f" => {
                        let f = f32::from_bits(v);
                        if f.is_finite() { format!("{f:?}") } else { format!("0x{v:x}") }
                    }
                    _ if v < 10 => v.to_string(),
                    _ => format!("0x{v:x}"),
                };
                let kind = if text.as_bytes()[0].is_ascii_digit() || text.starts_with('-') { Kind::Number } else { Kind::Word };
                self.p[i] = Piece::plain(&gap, text, kind);
            } else {
                let name = self.names.globals.get(&at).map_or_else(|| format!("g_{at:08x}"), |g| g.name.clone());
                self.p[i] = Piece::plain(&gap, name, Kind::Word);
            }
            i += 1;
        }
    }

    /// Bytes that `+ 1` moves a value of the type the letters stand for.
    fn unit_of(&self, name: &str) -> u32 {
        let letters = data_place(name).map_or("", |d| d.1);
        match letters.strip_prefix('p') {
            None => 1,
            Some("s") => 2,
            Some("c" | "b" | "") => 1,
            Some("d" | "l") => 8,
            Some(_) => 4,
        }
    }

    /// Is this star "what it points to" and not "times"?
    fn is_deref(&self, i: usize) -> bool {
        match i.checked_sub(1).map(|j| &self.p[j]) {
            None => true,
            Some(Piece::Chain(..)) => false,
            Some(Piece::Plain(t)) => match t.kind {
                Kind::Number | Kind::Quoted => false,
                Kind::Comment => true,
                Kind::Word => matches!(t.text.as_str(), "return" | "else" | "case" | "do"),
                // behind a cast it can only be this one, and the decompiler puts a space on both sides of "times"
                Kind::Sign => t.text != "]" && (t.text != ")" || self.p.get(i + 1).is_some_and(|n| n.gap().is_empty()) && self.p[i].gap().is_empty()),
            },
        }
    }

    /// For the piece behind `*(type *)`: where that begins, and the unit of the value it gives.
    fn cast_before(&self, i: usize) -> Option<(usize, u32)> {
        if i < 5 || !self.p[i - 1].is(")") {
            return None;
        }
        let mut j = i - 2;
        let mut stars = 0;
        while j > 1 && self.p[j].is("*") {
            stars += 1;
            j -= 1;
        }
        let kind = self.p[j].word()?;
        (stars > 0 && self.p[j - 1].is("(") && j > 1 && self.p[j - 2].is("*") && self.is_deref(j - 2)).then_some((j - 2, match stars {
            1 => 1,
            2 => size_of(kind),
            _ => 4,
        }))
    }

    fn functions(&mut self) {
        for p in &mut self.p {
            let Piece::Plain(t) = p else { continue };
            if t.kind != Kind::Word {
                continue;
            }
            let hex = t.text.strip_prefix("thunk_").unwrap_or(&t.text);
            if let Some(at) = hex.strip_prefix("FUN_").or_else(|| hex.strip_prefix("func_0x")).filter(|h| h.len() == 8).and_then(|h| u32::from_str_radix(h, 16).ok()) {
                t.text = self.names.function(at);
            }
        }
    }

    /// A variable or a chain at `i`, as the beginning of a chain, and the bytes that `+ 1` moves it.
    fn base(&self, i: usize) -> Option<(Chain, u32)> {
        match self.p.get(i)? {
            Piece::Chain(_, c) => Some((c.clone(), c.unit)),
            Piece::Plain(t) if t.kind == Kind::Word => {
                let v = self.vars.get(&t.text)?;
                // a field of a variable that is no pointer would be another thing
                let c = Chain { base: t.text.clone(), thing: false, path: Vec::new(), unit: 1, kind: String::new() };
                (!v.array).then(|| (c, v.unit()))
            }
            _ => None,
        }
    }

    /// `*(int *)(p + 0x10)` -> `p->f_10`, from the inside out.
    fn fields(&mut self) {
        for _ in 0..12 {
            let mut again = false;
            let mut i = 0;
            while i < self.p.len() {
                if let Some((from, to, c)) = self.field(i) {
                    let gap = self.p[from].gap().to_string();
                    self.p.splice(from..=to, [Piece::Chain(gap, c)]);
                    again = true;
                    i = from;
                }
                i += 1;
            }
            if !again {
                break;
            }
        }
    }

    /// A field whose base is at `i`: the pieces it takes, and what they become.
    fn field(&self, i: usize) -> Option<(usize, usize, Chain)> {
        // `*(code **)(*p + 0x24)`: the function at 0x24 of p's table
        if self.p[i].is("*") && i > 0 && self.p[i - 1].is("(") && let Some((mut c, unit)) = self.base(i + 1) && unit == 4 && self.p.get(i + 2)?.is("+") {
            let n = number(&self.plain(i + 3)?.text)?;
            let (from, u) = self.cast_before(i - 1)?;
            if self.p.get(i + 4)?.is(")") && u == 1 && self.p[from + 2].is("code") {
                c.path.extend([Step::Name("vtable".into()), Step::At(n)]);
                c.unit = 1;
                return Some((from, i + 4, c));
            }
        }
        // `*(int *)(*p + 0x24)`: what p points to is a pointer
        if self.p[i].is("*") && i > 0 && self.p[i - 1].is("(") && let Some((mut c, unit)) = self.base(i + 1) && unit == 4 && self.p.get(i + 2)?.is("+") && self.p.get(i + 4)?.is(")") {
            let n = number(&self.plain(i + 3)?.text)?;
            let (from, u) = self.cast_before(i - 1)?;
            c.path.extend([Step::At(0), Step::At(n)]);
            c.unit = u;
            return Some((from, i + 4, c));
        }
        // `*(code **)*p`: the first function of p's table
        if self.p[i].is("*") && let Some((mut c, unit)) = self.base(i + 1) && unit == 4 && self.p.get(i + 2)?.is(")") && let Some((from, 1)) = self.cast_before(i) && self.p[from + 2].is("code") {
            c.path.extend([Step::Name("vtable".into()), Step::At(0)]);
            c.unit = 1;
            return Some((from, i + 1, c));
        }
        let (mut c, unit) = self.base(i)?;
        let before = |n: usize| i.checked_sub(n).map(|j| &self.p[j]);
        if before(1)?.is("(") && self.p.get(i + 1)?.is("+") && self.p.get(i + 3)?.is(")") {
            let n = number(&self.plain(i + 2)?.text)?;
            let (from, u) = self.cast_before(i - 1)?;
            c.path.push(Step::At(n.checked_mul(unit)?));
            c.unit = u;
            return Some((from, i + 3, c));
        }
        // `*(u8 *)((int)p + 0x25a)`: counted in bytes
        if before(1)?.is(")") && before(2)?.is("int") && before(3)?.is("(") && before(4)?.is("(") && self.p.get(i + 1)?.is("+") && self.p.get(i + 3)?.is(")") {
            let n = number(&self.plain(i + 2)?.text)?;
            let (from, u) = self.cast_before(i - 4)?;
            c.path.push(Step::At(n));
            c.unit = u;
            return Some((from, i + 3, c));
        }
        // `*(int *)p`, of something that is no array
        if let Some((from, u)) = self.cast_before(i) && !["[", "("].iter().any(|s| self.p.get(i + 1).is_some_and(|t| t.is(s))) {
            c.path.push(Step::At(0));
            c.unit = u;
            return Some((from, i, c));
        }
        None
    }

    fn plain(&self, i: usize) -> Option<&Token> {
        match self.p.get(i)? {
            Piece::Plain(t) => Some(t),
            Piece::Chain(..) => None,
        }
    }

    /// What a chain's base is.
    fn class_of(&self, c: &Chain) -> Option<&String> {
        if c.kind.is_empty() { self.classes.get(&c.base) } else { self.names.kinds.get(c.kind.trim_end_matches('*').trim()) }
    }

    /// The names of the fields of a chain, and the class of its last one.
    fn resolve(&self, c: &Chain) -> (Vec<Step>, Option<String>) {
        let mut class = self.class_of(c).cloned();
        let mut path = c.path.clone();
        for s in &mut path {
            let field = match s {
                Step::At(n) => class.as_ref().and_then(|k| self.names.classes.get(k)?.fields.get(n)),
                Step::Name(name) => class.as_ref().and_then(|k| self.names.classes.get(k)?.fields.values().find(|f| f.name == *name)),
            };
            class = field.and_then(|f| f.class.clone()).filter(|c| self.names.classes.contains_key(c));
            if let Some(f) = field.filter(|f| is_name(&f.name)) {
                *s = Step::Name(f.name.clone());
            }
        }
        (path, class)
    }

    /// Finds out what variables point to and gives the fields their names.
    fn name_fields(&mut self) {
        let mut sets: HashMap<String, usize> = HashMap::new();
        for i in 1..self.p.len() {
            if self.p[i].is("=") && let Some(v) = self.p[i - 1].word() && self.vars.contains_key(v) {
                *sets.entry(v.into()).or_default() += 1;
            }
        }
        // `a = b->c` tells what a is, which may tell what d is in `d = a->e`
        for _ in 0..4 {
            let mut new = Vec::new();
            for i in 1..self.p.len() {
                let Some(v) = self.p[i - 1].word().filter(|v| self.p[i].is("=") && sets.get(*v) == Some(&1) && !self.classes.contains_key(*v)) else { continue };
                if self.vars.get(v).is_none_or(|v| v.array) || v.starts_with("param_") {
                    continue;
                }
                let mut j = i + 1;
                // over a cast
                if self.p.get(j).is_some_and(|t| t.is("(")) {
                    while self.p.get(j).is_some_and(|t| !t.is(")") && j < i + 6) {
                        j += 1;
                    }
                    j += 1;
                }
                let (Some(value), Some(end)) = (self.p.get(j), self.p.get(j + 1)) else { continue };
                let class = match value {
                    Piece::Chain(_, c) if end.is(";") && !c.path.is_empty() => self.resolve(c).1,
                    Piece::Plain(t) if t.kind == Kind::Word && end.is("(") => self.names.by_name.get(&t.text).and_then(|a| self.names.functions.get(a)).and_then(|f| self.class_of_type(signature(&f.signature)?.0)),
                    Piece::Plain(t) if t.kind == Kind::Word && end.is(";") => self.classes.get(&t.text).cloned(),
                    _ => None,
                };
                if let Some(c) = class {
                    new.push((v.to_string(), c));
                }
            }
            if new.is_empty() {
                break;
            }
            self.classes.extend(new);
        }
        // with a known class, or where other fields are used, `p[3]` and `*p` are fields too
        let objects: HashSet<String> = self.p.iter().filter_map(|p| if let Piece::Chain(_, c) = p { (!c.path.is_empty() && !c.thing).then(|| c.base.clone()) } else { None }).collect();
        let mut i = 0;
        while i < self.p.len() {
            if let Some((c, unit)) = self.p[i].word().filter(|v| self.classes.contains_key(*v) || objects.contains(*v)).and_then(|_| self.base(i)) && unit > 1 {
                let one = |n: u32, unit| Chain { path: vec![Step::At(n)], unit, ..c.clone() };
                let gives = self.p[i].word().and_then(|v| self.vars.get(v)).map_or(1, |v| if v.stars > 1 { size_of(&v.kind) } else { 1 });
                if self.p.get(i + 1).is_some_and(|t| t.is("[")) && self.p.get(i + 3).is_some_and(|t| t.is("]")) && let Some(n) = self.plain(i + 2).and_then(|t| number(&t.text)) {
                    let new = Piece::Chain(self.p[i].gap().into(), one(n * unit, gives));
                    self.p.splice(i..i + 4, [new]);
                } else if i > 0 && self.p[i - 1].is("*") && self.is_deref(i - 1) && !self.p.get(i + 1).is_some_and(|t| t.is("[") || t.is("(")) {
                    let new = Piece::Chain(self.p[i - 1].gap().into(), one(0, gives));
                    self.p.splice(i - 1..=i, [new]);
                    i -= 1;
                }
            }
            i += 1;
        }
        self.fields();
        let new: Vec<(usize, Vec<Step>)> = self.p.iter().enumerate().filter_map(|(i, p)| if let Piece::Chain(_, c) = p { Some((i, self.resolve(c).0)) } else { None }).collect();
        for (i, path) in new {
            if let Piece::Chain(_, c) = &mut self.p[i] {
                c.path = path;
            }
        }
    }

    /// `p + 0x10` as a value -> `&p->f_10`, for what is known to be an object.
    fn addresses(&mut self) {
        let mut objects: HashSet<String> = self.classes.keys().cloned().collect();
        let mut inner: HashSet<String> = HashSet::new();
        for p in &self.p {
            if let Piece::Chain(_, c) = p && !c.path.is_empty() {
                objects.insert(c.base.clone());
                for n in 1..c.path.len() {
                    inner.insert(self.chain(&Chain { path: c.path[..n].to_vec(), ..c.clone() }));
                }
            }
        }
        let mut i = 1;
        while i + 3 < self.p.len() {
            let ends = |t: &Piece| t.is(")") || t.is(",") || t.is(";");
            let begins = |t: &Piece| t.is("(") || t.is(",") || t.is("=");
            let n = self.plain(i + 2).filter(|_| self.p[i + 1].is("+") && ends(&self.p[i + 3]) && begins(&self.p[i - 1])).and_then(|t| number(&t.text));
            if let Some(n) = n && let Some((mut c, unit)) = self.base(i) {
                let object = if c.path.is_empty() { c.thing || !c.kind.is_empty() || objects.contains(&c.base) } else { inner.contains(&self.chain(&c)) };
                // a small step of something that counts stays a sum
                if object && n >= 4 && let Some(n) = n.checked_mul(unit) {
                    c.path.push(Step::At(n));
                    c.unit = 1;
                    let gap = self.p[i].gap().to_string();
                    self.p.splice(i..i + 3, [Piece::plain(&gap, "&", Kind::Sign), Piece::Chain(String::new(), c)]);
                }
            }
            i += 1;
        }
    }

    /// The line with the function's name, and new names for its parameters.
    fn head(&self, locals: &HashMap<String, String>) -> (String, HashMap<String, String>) {
        let name = self.names.function(self.at);
        let raw = {
            let t = self.p.iter().position(|t| t.is("{")).unwrap_or(0);
            let s: String = self.p[..t].iter().map(|p| if let Piece::Plain(t) = p { if t.kind == Kind::Comment { String::new() } else { format!("{}{}", t.gap, t.text) } } else { String::new() }).collect();
            s.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let known = self.info.filter(|i| i.is_named() && !i.signature.is_empty()).and_then(|i| signature(&i.signature));
        let (ret, params) = known.clone().or_else(|| signature(&raw)).unwrap_or(("void ", Vec::new()));
        let mut new = HashMap::new();
        let mut used: HashSet<String> = self.vars.keys().filter(|v| !v.starts_with("param_")).cloned().collect();
        let first_is_object = self.classes.contains_key("param_1") || self.p.iter().filter(|p| matches!(p, Piece::Chain(_, c) if c.base == "param_1")).count() >= 2;
        let mut texts = Vec::new();
        for (i, p) in params.iter().enumerate() {
            let old = format!("param_{}", i + 1);
            let (kind, own) = parameter(p);
            let mut own = own.filter(|n| is_name(n)).or_else(|| locals.get(&old).cloned().filter(|n| is_name(n))).unwrap_or_else(|| if i == 0 && first_is_object { "self".into() } else { format!("arg{}", i + 1) });
            if !used.insert(own.clone()) {
                own = format!("arg{}", i + 1);
                used.insert(own.clone());
            }
            let class = self.classes.get(&old).filter(|_| known.is_none()).and_then(|c| self.names.classes.get(c)).filter(|c| !c.kind.is_empty());
            texts.push(match class {
                Some(c) => format!("{} *{own}", c.kind),
                None if kind.contains("(*") => plain_types(&kind),
                None => {
                    let k = plain_types(&kind);
                    if k.ends_with('*') { format!("{k}{own}") } else { format!("{k} {own}") }
                }
            });
            new.insert(old, own);
        }
        // the text may have more of them than the name's author saw
        for v in self.vars.keys().filter(|v| v.starts_with("param_")) {
            if !new.contains_key(v) {
                new.insert(v.clone(), format!("arg{}", &v[6..]));
            }
        }
        let ret = Some(plain_types(ret)).filter(|r| !r.is_empty()).unwrap_or("void".into());
        let space = if ret.ends_with('*') { "" } else { " " };
        (format!("{ret}{space}{name}({})", if texts.is_empty() { "void".into() } else { texts.join(", ") }), new)
    }

    fn rename(&mut self, new: HashMap<String, String>) {
        let mut taken: HashSet<String> = self.words();
        let mut fine: HashMap<String, String> = HashMap::new();
        let mut all: Vec<_> = new.into_iter().filter(|(a, b)| self.vars.contains_key(a) && a != b && is_name(b)).collect();
        all.sort();
        for (a, b) in all {
            // two variables with one name would be a lie
            if taken.insert(b.clone()) {
                fine.insert(a, b);
            }
        }
        for p in &mut self.p {
            let w = match p {
                Piece::Plain(t) if t.kind == Kind::Word => &mut t.text,
                Piece::Chain(_, c) if !c.thing && c.kind.is_empty() => &mut c.base,
                _ => continue,
            };
            if let Some(b) = fine.get(w) {
                *w = b.clone();
            }
        }
        for (a, b) in fine {
            if let Some(v) = self.vars.remove(&a) {
                self.vars.insert(b.clone(), v);
            }
            if let Some(c) = self.classes.remove(&a) {
                self.classes.insert(b, c);
            }
        }
    }

    fn words(&self) -> HashSet<String> {
        self.p.iter().filter_map(|p| match p {
            Piece::Plain(t) if t.kind == Kind::Word => Some(t.text.clone()),
            Piece::Chain(_, c) => Some(c.base.clone()),
            _ => None,
        }).collect()
    }

    /// Names for variables nobody named, from what is put into them.
    fn temporaries(&mut self) {
        let mut sets: HashMap<&str, usize> = HashMap::new();
        let mut new: Vec<(String, String)> = Vec::new();
        for i in 1..self.p.len() {
            if self.p[i].is("=") && let Some(v) = self.p[i - 1].word() {
                *sets.entry(v).or_default() += 1;
            }
        }
        let once = |v: &str| is_temporary(v) && sets.get(v) == Some(&1);
        for i in 1..self.p.len() {
            let Some(v) = self.p[i - 1].word().filter(|v| self.p[i].is("=") && once(v)) else { continue };
            let mut j = i + 1;
            if self.p.get(j).is_some_and(|t| t.is("(")) {
                while self.p.get(j).is_some_and(|t| !t.is(")") && j < i + 6) {
                    j += 1;
                }
                j += 1;
            }
            match (self.p.get(j), self.p.get(j + 1)) {
                (Some(Piece::Plain(t)), Some(n)) if n.is("(") && t.kind == Kind::Word && t.text.as_bytes()[0].is_ascii_alphabetic() && !crate::names::is_placeholder(&t.text) && !is_keyword(&t.text) && !self.vars.contains_key(&t.text) => {
                    let name = as_variable(t.text.trim_start_matches("maybe_"));
                    // a whole sentence is no name
                    if name.len() <= 32 {
                        new.push((v.into(), name));
                    }
                }
                (Some(Piece::Chain(_, c)), Some(n)) if n.is(";") => match c.path.last() {
                    Some(Step::At(n)) => new.push((v.into(), format!("f{n:x}"))),
                    Some(Step::Name(n)) => new.push((v.into(), n.trim_start_matches("maybe_").into())),
                    None => {}
                },
                _ => {}
            }
        }
        let mut returned: Vec<&str> = (1..self.p.len().saturating_sub(1)).filter(|i| self.p[i - 1].is("return") && self.p[i + 1].is(";")).filter_map(|i| self.p[i].word()).filter(|v| is_temporary(v)).collect();
        returned.sort_unstable();
        returned.dedup();
        if let [v] = returned[..] && !new.iter().any(|(a, _)| a == v) {
            new.push((v.into(), "result".into()));
        }
        let mut letters = ["i", "j", "k", "n", "m"].iter();
        let mut seen = HashSet::new();
        for w in self.p.windows(6) {
            // v = v + 1;
            if w[1].is("=") && w[3].is("+") && w[4].is("1") && w[5].is(";") && let (Some(a), Some(b)) = (w[0].word(), w[2].word()) && a == b && is_temporary(a) && seen.insert(a) && !new.iter().any(|(v, _)| v == a) && let Some(l) = letters.next() {
                new.push((a.into(), l.to_string()));
            }
        }
        // one at a time: the second one that wants a name does not get it
        self.rename(new.into_iter().rev().collect());
    }

    fn types(&mut self) {
        // a pointer to a known object, if all that is done with it is to use its fields
        let mut other: HashSet<String> = HashSet::new();
        let open = self.p.iter().position(|t| t.is("{")).unwrap_or(0);
        for i in open..self.p.len().saturating_sub(1) {
            if let Some(v) = self.p[i].word() && (self.p[i + 1].is("+") || self.p[i + 1].is("[") || self.p[i + 1].is("-")) {
                other.insert(v.into());
            }
        }
        let mut done = HashSet::new();
        let mut i = open;
        while i < self.p.len() {
            if let Some(v) = self.p[i].word().map(str::to_string) && let Some(var) = self.vars.get(&v) && !var.array && done.insert(v.clone()) && !other.contains(&v)
                && let Some(kind) = self.classes.get(&v).and_then(|c| self.names.classes.get(c)).map(|c| c.kind.clone()).filter(|k| !k.is_empty())
            {
                let from = i - var.stars - 1;
                if self.p[from].word() == Some(&var.kind) && self.p[from + 1..i].iter().all(|t| t.is("*")) {
                    let gap = self.p[from].gap().to_string();
                    self.p.splice(from..i, [Piece::plain(&gap, kind, Kind::Word), Piece::plain(" ", "*", Kind::Sign)]);
                    i = from + 2;
                    self.p[i].set_gap(String::new());
                }
            }
            i += 1;
        }
        for p in &mut self.p {
            if let Piece::Plain(t) = p && t.kind == Kind::Word && let Some(n) = plain_type(&t.text) {
                t.text = n.into();
            }
        }
    }
}

