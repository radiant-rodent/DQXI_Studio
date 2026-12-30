//! Find Usages for the decompiled C: every place a function or global is named in another
//! function's source. Built in the background from `decomp/readable/functions/` (falling back
//! to the Ghidra file), ~18,000 files.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use dqxi_decomp::program::Func;
use dqxi_decomp::project::Calls;

use crate::ui::syntax::{self, Tok};
use crate::ui::Lang;

/// A name that is used in a function.
#[derive(Clone, Debug, PartialEq)]
pub struct Usage {
    /// index into `CodeIndex::functions` of the function whose source names the symbol
    pub caller: usize,
    /// 1-based line in that function's source; 0 when only the machine code is known
    pub line: u32,
    /// the source line, trimmed
    pub snippet: String,
    /// called (`name(`) rather than referenced (`&name`, a value, a pointer)
    pub call: bool,
}

pub type Usages = HashMap<String, Vec<Usage>>;

/// What one scan needs to know about the program.
#[derive(Default)]
pub struct Catalogue {
    /// (function index, readable source, fallback source, function name)
    pub files: Vec<(usize, PathBuf, PathBuf, String)>,
    /// function name -> canonical name (itself)
    pub names: HashSet<String>,
    /// sorted function start addresses and their names, for `func_00336A38` / `FUN_00336a38`
    pub by_addr: Vec<(u32, String)>,
    pub globals: HashSet<String>,
}

impl Catalogue {
    /// Canonical symbol name for an identifier, if it names a function or global.
    pub fn resolve(&self, word: &str) -> Option<String> {
        if self.names.contains(word) || self.globals.contains(word) {
            return Some(word.to_string());
        }
        let hex = word.rsplit('_').next()?;
        if hex.len() == 8 && hex.chars().all(|c| c.is_ascii_hexdigit()) && word.len() > 9 {
            let addr = u32::from_str_radix(hex, 16).ok()?;
            let i = self.by_addr.binary_search_by_key(&addr, |(a, _)| *a).ok()?;
            return Some(self.by_addr[i].1.clone());
        }
        None
    }
}

/// All usages in one function's source text.
pub fn scan_source(cat: &Catalogue, caller: usize, caller_name: &str, text: &str, out: &mut Usages) {
    let tokens = syntax::tokenize(text, Lang::C);
    let mut line_starts = vec![0usize];
    line_starts.extend(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1));
    let mut seen_on_line: HashSet<(String, usize)> = HashSet::new();
    for (k, t) in tokens.iter().enumerate() {
        if !matches!(t.kind, Tok::Ident | Tok::Function | Tok::Global | Tok::Constant) {
            continue;
        }
        let word = &text[t.start..t.end];
        let Some(name) = cat.resolve(word) else { continue };
        let line = line_starts.partition_point(|s| *s <= t.start);
        // the function's own signature line is its definition, not a use
        if name == caller_name && k + 1 < tokens.len() && line_is_signature(text, &line_starts, line) {
            continue;
        }
        if !seen_on_line.insert((name.clone(), line)) {
            continue;
        }
        let ls = line_starts[line - 1];
        let le = line_starts.get(line).map(|e| e - 1).unwrap_or(text.len());
        let snippet: String = text[ls..le].trim().chars().take(140).collect();
        let call = tokens.get(k + 1).is_some_and(|n| &text[n.start..n.end] == "(");
        out.entry(name).or_default().push(Usage { caller, line: line as u32, snippet, call });
    }
}

/// A top-level line (no indentation) that is not a comment: the C signature.
fn line_is_signature(text: &str, line_starts: &[usize], line: usize) -> bool {
    let ls = line_starts[line - 1];
    let first = text.as_bytes().get(ls).copied().unwrap_or(b' ');
    !matches!(first, b' ' | b'\t' | b'/' | b'*' | b'{' | b'}')
}

#[derive(Clone, Default)]
pub struct UsageIndex(Arc<OnceLock<Usages>>);

impl UsageIndex {
    /// The calls in the machine code: known at once, without any C.
    pub fn of_calls(cat: Arc<Catalogue>, calls: Arc<Calls>, funcs: Arc<Vec<Func>>) -> Self {
        let index = Self::default();
        let cell = index.0.clone();
        std::thread::spawn(move || {
            let mut out = Usages::new();
            let place = |at: u32| cat.by_addr.binary_search_by_key(&at, |(a, _)| *a).ok();
            for c in &calls.list {
                let (Some(caller), Some(to)) = (place(funcs[c.from as usize].address), place(c.to)) else { continue };
                out.entry(cat.by_addr[to].1.clone()).or_default().push(Usage { caller, line: 0, snippet: format!("call at 0x{:08X}", c.at), call: true });
            }
            _ = cell.set(out);
        });
        index
    }

    pub fn start(cat: Arc<Catalogue>) -> Self {
        let index = Self::default();
        let cell = index.0.clone();
        std::thread::Builder::new()
            .name("code-usages".into())
            .spawn(move || {
                let mut out = Usages::new();
                for (caller, path, fallback, name) in &cat.files {
                    let text = std::fs::read_to_string(path).or_else(|_| std::fs::read_to_string(fallback));
                    if let Ok(text) = text {
                        scan_source(&cat, *caller, name, &text, &mut out);
                    }
                }
                for list in out.values_mut() {
                    list.sort_by_key(|u| (u.caller, u.line));
                }
                let _ = cell.set(out);
            })
            .ok();
        index
    }

    pub fn ready(&self) -> bool {
        self.0.get().is_some()
    }

    pub fn get(&self, name: &str) -> Option<&[Usage]> {
        self.0.get()?.get(name).map(Vec::as_slice)
    }

    pub fn count(&self, name: &str) -> Option<usize> {
        let all = self.0.get()?;
        Some(all.get(name).map(Vec::len).unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat() -> Catalogue {
        Catalogue {
            files: Vec::new(),
            names: ["Foo", "Bar"].iter().map(|s| s.to_string()).collect(),
            by_addr: vec![(0x00336A38, "Alloc".to_string())],
            globals: ["g_table"].iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn calls_references_and_func_names_resolve() {
        let text = "/*\n * Bar - calls Foo.\n */\nvoid Bar(void)\n{\n  Foo(1);\n  p = func_00336A38(&g_table, Foo);\n  Bar();\n}\n";
        let mut out = Usages::new();
        scan_source(&cat(), 7, "Bar", text, &mut out);
        let foo = &out["Foo"];
        assert_eq!(foo.len(), 2, "one call and one reference, the comment does not count");
        assert_eq!((foo[0].line, foo[0].call, foo[0].snippet.as_str()), (6, true, "Foo(1);"));
        assert_eq!((foo[1].line, foo[1].call), (7, false));
        assert_eq!(out["Alloc"][0].line, 7);
        assert_eq!(out["g_table"][0].caller, 7);
        assert_eq!(out["Bar"].len(), 1, "the recursive call counts, the signature does not");
        assert_eq!(out["Bar"][0].line, 8);
    }
}
