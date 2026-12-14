//! Argument types of Squirrel calls, inferred from every call site in the decompiled scripts.
//!
//! Squirrel has no type annotations and engine natives carry no parameter names, so the editor
//! learns what each argument is from how the game's own scripts call it: literals give the type
//! directly (`GetScenarioFlag(2)` -> Int32), a variable gives the type of the literal it was last
//! assigned in the same file (`local id = 5; Foo(id)`).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use crate::ui::syntax::{self, Tok, Token};
use crate::ui::Lang;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum SqType {
    Int,
    Float,
    String,
    Bool,
    Null,
    Table,
    Array,
    Function,
}

impl SqType {
    pub fn name(self) -> &'static str {
        match self {
            SqType::Int => "Int32",
            SqType::Float => "Float32",
            SqType::String => "String",
            SqType::Bool => "Bool",
            SqType::Null => "Null",
            SqType::Table => "Table",
            SqType::Array => "Array",
            SqType::Function => "Function",
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct ArgStats {
    /// how often each type was seen at this position
    pub types: BTreeMap<SqType, u32>,
    /// calls whose argument could not be typed (expressions, call results, parameters)
    pub unknown: u32,
    pub int_min: Option<i64>,
    pub int_max: Option<i64>,
    /// a few distinct literal values, as written
    pub samples: Vec<String>,
}

impl ArgStats {
    fn add(&mut self, ty: Option<SqType>, literal: Option<&str>) {
        match ty {
            Some(t) => *self.types.entry(t).or_default() += 1,
            None => self.unknown += 1,
        }
        if let (Some(SqType::Int), Some(lit)) = (ty, literal)
            && let Some(v) = parse_int(lit) {
                self.int_min = Some(self.int_min.map_or(v, |m| m.min(v)));
                self.int_max = Some(self.int_max.map_or(v, |m| m.max(v)));
            }
        if let Some(lit) = literal
            && self.samples.len() < 4 && lit.len() <= 32 && !self.samples.iter().any(|s| s == lit) {
                self.samples.push(lit.to_string());
            }
    }

    /// `Int32`, `Int32 | String`, or `any` when nothing literal was ever passed.
    pub fn type_label(&self) -> String {
        let total: u32 = self.types.values().sum();
        if total == 0 {
            return "any".into();
        }
        let mut by_count: Vec<(&SqType, &u32)> = self.types.iter().collect();
        by_count.sort_by(|a, b| b.1.cmp(a.1));
        // drop types seen in under 5% of the typed calls (decompiler noise, null placeholders)
        let names: Vec<&str> = by_count
            .iter()
            .filter(|(_, n)| **n * 20 >= total)
            .map(|(t, _)| t.name())
            .collect();
        names.join(" | ")
    }

    /// `type: Int32 · values 0–53 · 412 typed calls`
    pub fn describe(&self) -> String {
        let total: u32 = self.types.values().sum();
        let mut parts = vec![format!("type: {}", self.type_label())];
        if let (Some(lo), Some(hi)) = (self.int_min, self.int_max) {
            parts.push(if lo == hi { format!("always {lo}") } else { format!("values {lo}\u{2013}{hi}") });
        } else if !self.samples.is_empty() {
            parts.push(format!("e.g. {}", self.samples.join(", ")));
        }
        parts.push(format!("{total} typed call(s){}", if self.unknown > 0 { format!(", {} untyped", self.unknown) } else { String::new() }));
        parts.join("  \u{b7}  ")
    }
}

#[derive(Clone, Default, Debug)]
pub struct CallStats {
    pub calls: u32,
    /// argument count -> number of calls
    pub arities: BTreeMap<usize, u32>,
    pub args: Vec<ArgStats>,
}

impl CallStats {
    /// The argument count most calls use.
    pub fn usual_arity(&self) -> usize {
        self.arities.iter().max_by_key(|(_, n)| **n).map(|(a, _)| *a).unwrap_or(0)
    }

    /// Parameter list with types: `arg1: Int32, arg2: Int32` (names supplied by the caller
    /// when known, e.g. a script function's own parameter names).
    pub fn typed_params(&self, names: &[&str]) -> String {
        let n = self.usual_arity().max(names.iter().filter(|n| **n != "...").count());
        (0..n)
            .map(|i| {
                let name = names.get(i).filter(|n| **n != "...").map(|s| s.to_string()).unwrap_or(format!("arg{}", i + 1));
                match self.args.get(i) {
                    Some(a) => format!("{name}: {}", a.type_label()),
                    None => name,
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub type CallTypes = HashMap<String, CallStats>;

fn parse_int(lit: &str) -> Option<i64> {
    let (neg, body) = match lit.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, lit),
    };
    let v = if let Some(h) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).ok()?
    } else {
        body.parse::<i64>().ok()?
    };
    Some(if neg { -v } else { v })
}

fn literal_type(text: &str, toks: &[Token]) -> Option<(SqType, String)> {
    let piece = |t: &Token| &text[t.start..t.end];
    match toks {
        [t] => {
            let w = piece(t);
            match t.kind {
                Tok::Number | Tok::Address => {
                    let float = !w.starts_with("0x") && (w.contains('.') || w.contains('e'));
                    Some((if float { SqType::Float } else { SqType::Int }, w.to_string()))
                }
                Tok::String => Some((SqType::String, w.to_string())),
                Tok::Keyword if w == "true" || w == "false" => Some((SqType::Bool, w.to_string())),
                Tok::Keyword if w == "null" => Some((SqType::Null, w.to_string())),
                _ => None,
            }
        }
        [m, n] if piece(m) == "-" && matches!(n.kind, Tok::Number | Tok::Address) => {
            let lit = format!("-{}", piece(n));
            let float = lit.contains('.');
            Some((if float { SqType::Float } else { SqType::Int }, lit))
        }
        [first, ..] if piece(first) == "{" => Some((SqType::Table, "{\u{2026}}".into())),
        [first, ..] if piece(first) == "[" => Some((SqType::Array, "[\u{2026}]".into())),
        [first, ..] if piece(first) == "function" => Some((SqType::Function, "function".into())),
        _ => None,
    }
}

/// Add every call in one decompiled file to `out`.
pub fn scan_text(text: &str, out: &mut CallTypes) {
    let toks = syntax::tokenize(text, Lang::Nut);
    let piece = |t: &Token| &text[t.start..t.end];
    // last literal assigned to each variable name in this file, in token order
    let mut vars: HashMap<&str, (SqType, String)> = HashMap::new();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        // `local x = <literal>` / `x = <literal>` / `x <- <literal>` up to `;`
        if matches!(t.kind, Tok::Ident)
            && let Some(op) = toks.get(i + 1) {
                let op_text = piece(op);
                if op_text == "=" || op_text == "<-" {
                    let end = toks[i + 2..].iter().position(|x| piece(x) == ";").map(|p| i + 2 + p).unwrap_or(toks.len());
                    if let Some(lit) = literal_type(text, &toks[i + 2..end]) {
                        vars.insert(piece(&t), lit);
                    } else {
                        vars.remove(piece(&t));
                    }
                }
            }
        let callee = matches!(t.kind, Tok::Function | Tok::Ident)
            && toks.get(i + 1).is_some_and(|p| piece(p) == "(")
            && !(i > 0 && toks[i - 1].kind == Tok::Keyword && piece(&toks[i - 1]) == "function");
        if !callee {
            i += 1;
            continue;
        }
        // split the argument list at depth-1 commas
        let mut depth = 0i32;
        let mut args: Vec<(usize, usize)> = Vec::new();
        let mut start = i + 2;
        let mut j = i + 1;
        let mut closed = false;
        while j < toks.len() {
            let p = piece(&toks[j]);
            if toks[j].kind == Tok::Punct {
                match p {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" | "}" => {
                        depth -= 1;
                        if depth == 0 {
                            if j > start {
                                args.push((start, j));
                            }
                            closed = true;
                            break;
                        }
                    }
                    "," if depth == 1 => {
                        args.push((start, j));
                        start = j + 1;
                    }
                    ";" => break,
                    _ => {}
                }
            }
            j += 1;
        }
        if closed {
            let stats = out.entry(piece(&t).to_string()).or_default();
            stats.calls += 1;
            *stats.arities.entry(args.len()).or_default() += 1;
            if stats.args.len() < args.len() {
                stats.args.resize_with(args.len(), ArgStats::default);
            }
            for (k, (a, b)) in args.iter().enumerate() {
                let slice = &toks[*a..*b];
                let lit = literal_type(text, slice).or_else(|| match slice {
                    [v] if v.kind == Tok::Ident => vars.get(piece(v)).cloned(),
                    _ => None,
                });
                match lit {
                    Some((ty, l)) => stats.args[k].add(Some(ty), Some(&l)),
                    None => stats.args[k].add(None, None),
                }
            }
        }
        i += 1;
    }
}

/// Filled in the background once the script list is known.
#[derive(Clone, Default)]
pub struct CallTypeIndex(Arc<OnceLock<CallTypes>>);

impl CallTypeIndex {
    pub fn start(paths: Vec<PathBuf>) -> Self {
        let index = Self::default();
        let cell = index.0.clone();
        std::thread::spawn(move || {
            let mut out = CallTypes::new();
            for path in paths {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    scan_text(&text, &mut out);
                }
            }
            let _ = cell.set(out);
        });
        index
    }

    pub fn get(&self, name: &str) -> Option<&CallStats> {
        self.0.get()?.get(name)
    }

    pub fn ready(&self) -> bool {
        self.0.get().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_and_variables_are_typed() {
        let mut out = CallTypes::new();
        scan_text(
            "local id = 5;\nFoo(1, \"a\", id, 2.5, -3, true, null, Bar(1));\nFoo(7, @\"b\", x, 1.0, 0x10, false, null, 0);\nfunction Foo(a) {}",
            &mut out,
        );
        let foo = &out["Foo"];
        assert_eq!(foo.calls, 2);
        assert_eq!(foo.usual_arity(), 8);
        assert_eq!(foo.args[0].type_label(), "Int32");
        assert_eq!((foo.args[0].int_min, foo.args[0].int_max), (Some(1), Some(7)));
        assert_eq!(foo.args[1].type_label(), "String");
        assert_eq!(foo.args[2].type_label(), "Int32", "id was assigned 5");
        assert_eq!(foo.args[2].unknown, 1, "x is unknown");
        assert_eq!(foo.args[3].type_label(), "Float32");
        assert_eq!(foo.args[4].int_min, Some(-3));
        assert_eq!(foo.args[5].type_label(), "Bool");
        assert_eq!(foo.args[6].type_label(), "Null");
        assert_eq!(foo.args[7].unknown, 1, "a call result is untyped");
        assert_eq!(out["Bar"].args[0].type_label(), "Int32");
        assert!(foo.args[0].describe().starts_with("type: Int32  \u{b7}  values 1\u{2013}7"));
    }

    #[test]
    fn typed_params_use_given_names() {
        let mut out = CallTypes::new();
        scan_text("TrgEvent(3); TrgEvent(4);", &mut out);
        assert_eq!(out["TrgEvent"].typed_params(&["type"]), "type: Int32");
        assert_eq!(out["TrgEvent"].typed_params(&[]), "arg1: Int32");
        scan_text("Zero();", &mut out);
        assert_eq!(out["Zero"].typed_params(&[]), "");
    }
}

#[cfg(test)]
mod corpus {
    /// Prints what the index infers from the real scripts (run with --ignored --nocapture).
    #[test]
    #[ignore]
    fn print_real_types() {
        let mut out = super::CallTypes::new();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../game_assets/scripts/packs");
        for p in crate::data::walk_ext(&root, &["nut"]) {
            if p.to_string_lossy().ends_with(".decompiled.nut") {
                super::scan_text(&std::fs::read_to_string(&p).unwrap(), &mut out);
            }
        }
        println!("names: {}", out.len());
        for n in ["GetScenarioFlag", "SetScenarioFlag", "DialogOpen", "CameraZoom", "GetActorID", "TrgEvent", "RegistThread"] {
            if let Some(s) = out.get(n) {
                println!("{n}: calls={} arity={:?} -> ({})", s.calls, s.arities, s.typed_params(&[]));
                for (i, a) in s.args.iter().enumerate() {
                    println!("   {}: {}", i + 1, a.describe());
                }
            }
        }
    }
}
