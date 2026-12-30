//! Symbol tables behind the code views: what a word is, its documentation and where it
//! is defined. `CSymbols` covers C and ARM assembly (functions, globals, structs,
//! addresses, mnemonics); `NutSymbols` covers Squirrel source and bytecode listings
//! (this script's functions, functions of other packs, engine natives, opcodes).

use crate::data::code::CodeIndex;
use crate::data::scripts::{local_callers, FuncMeta, ScriptIndex};
use crate::ui::code_docs;
use crate::ui::code_view::{match_score, Completion, Hover, Symbols, Target, UsageItem};
use crate::ui::syntax::{Tok, ADDR_MAX, ADDR_MIN};

fn parse_hex(word: &str) -> Option<u32> {
    let w = word.trim_start_matches('#').trim_start_matches('-');
    let w = w.strip_prefix("0x").or_else(|| w.strip_prefix("0X")).unwrap_or(w);
    if w.is_empty() || w.len() > 8 || !w.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(w, 16).ok()?;
    ((ADDR_MIN as u32..ADDR_MAX as u32).contains(&v)).then_some(v)
}

pub fn function_hover(code: &CodeIndex, index: usize, at: Option<u32>) -> Hover {
    let f = &code.functions[index];
    let mut doc = code.doc_comment(index).unwrap_or_default();
    // the title already shows the signature; drop the duplicate line and the source pointer
    doc = doc
        .lines()
        .filter(|l| !l.starts_with("Signature:") && !l.starts_with("Source:") && !l.starts_with("Address:"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    if doc.starts_with(&format!("{} - ", f.name)) {
        doc = doc[f.name.len() + 3..].to_string();
    }
    let offset = at.filter(|a| *a != f.address).map(|a| format!("+0x{:X}", a - f.address)).unwrap_or_default();
    let mut location = format!("{}{offset}  \u{b7}  {}  \u{b7}  {} bytes", f.addr_hex(), f.mode, f.size);
    if let Some(p) = &f.patch {
        location.push_str(&format!("  \u{b7}  patched ({p})"));
    }
    if let Some(n) = code.count_usages(&f.name) {
        location.push_str(&format!("  \u{b7}  {n} usage(s), Alt+F7"));
    }
    Hover {
        kind: if f.status == "cave" { "patch code".into() } else { "function".into() },
        title: if f.signature.is_empty() { format!("{}()", f.name) } else { f.signature.clone() },
        doc,
        location,
        target: Some(Target::Function(at.unwrap_or(f.address))),
        others: Vec::new(),
        params: Vec::new(),
    }
}

/// The first call of `name` in `text` that has arguments, e.g. `GetScenarioFlag(0)`.
pub fn example_call(text: &str, name: &str) -> Option<String> {
    let needle = format!("{name}(");
    let mut from = 0;
    while let Some(at) = text[from..].find(&needle) {
        let start = from + at;
        from = start + needle.len();
        if text[..start].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let rest = &text[start + needle.len()..];
        let mut depth = 1;
        let mut end = None;
        for (i, c) in rest.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
                '\n' => break,
                _ => {}
            }
        }
        if let Some(e) = end.filter(|e| *e > 0 && *e < 100) {
            return Some(format!("{name}({})", &rest[..e]));
        }
    }
    None
}

pub struct CSymbols<'a> {
    pub code: &'a CodeIndex,
}

impl CSymbols<'_> {
    fn global_hover(&self, name: &str) -> Option<Hover> {
        let g = self.code.symbols.globals.get(name)?;
        Some(Hover {
            kind: "global".into(),
            title: format!("extern {};", g.decl),
            doc: g.doc.clone(),
            location: format!("0x{:08X}  \u{b7}  globals.h:{}", g.address, g.line),
            target: Some(Target::File { path: self.code.symbols.globals_path.clone(), line: g.line }),
            others: Vec::new(),
            params: Vec::new(),
        })
    }

    fn struct_hover(&self, name: &str) -> Option<Hover> {
        let s = self.code.symbols.structs.get(name)?;
        let mut doc = s.doc.clone();
        if !s.fields.is_empty() {
            doc.push_str("\n\n");
            doc.push_str(&s.fields.join("\n"));
            if s.field_count > s.fields.len() {
                doc.push_str(&format!("\n\u{2026} {} more fields", s.field_count - s.fields.len()));
            }
        }
        Some(Hover {
            kind: "struct".into(),
            title: format!("struct {}", s.name),
            doc,
            location: format!("{}structs.h:{}", if s.size.is_empty() { String::new() } else { format!("sizeof {}  \u{b7}  ", s.size) }, s.line),
            target: Some(Target::File { path: self.code.symbols.structs_path.clone(), line: s.line }),
            others: Vec::new(),
            params: Vec::new(),
        })
    }

    fn address_hover(&self, addr: u32) -> Option<Hover> {
        if let Some(i) = self.code.find_addr(addr) {
            return Some(function_hover(self.code, i, Some(addr)));
        }
        let g = self.code.symbols.globals.values().find(|g| g.address == addr)?;
        self.global_hover(&g.name.clone())
    }
}

impl Symbols for CSymbols<'_> {
    fn refine(&self, word: &str, kind: Tok) -> Tok {
        match kind {
            Tok::Ident | Tok::Function | Tok::Global | Tok::Constant => {
                if self.code.by_name.contains_key(word) {
                    Tok::Function
                } else if self.code.symbols.globals.contains_key(word) {
                    Tok::Global
                } else if self.code.symbols.structs.contains_key(word) {
                    Tok::Type
                } else if kind == Tok::Function && word.starts_with("func_") {
                    Tok::Function
                } else {
                    kind
                }
            }
            other => other,
        }
    }

    fn lookup(&self, word: &str, kind: Tok, _text: &str) -> Option<Hover> {
        match kind {
            Tok::Mnemonic => {
                let (name, doc) = code_docs::arm_mnemonic(word)?;
                Some(Hover { kind: "instruction".into(), title: name, doc: doc.into(), ..Default::default() })
            }
            Tok::Register => Some(Hover {
                kind: "register".into(),
                title: word.to_string(),
                doc: code_docs::arm_register(word)?.into(),
                ..Default::default()
            }),
            Tok::Address | Tok::Number => self.address_hover(parse_hex(word)?),
            Tok::Type => self.struct_hover(word),
            Tok::Global => self.global_hover(word),
            Tok::Function | Tok::Ident | Tok::Constant | Tok::Label | Tok::Field => {
                if let Some(i) = self.code.find_name(word) {
                    return Some(function_hover(self.code, i, None));
                }
                self.global_hover(word).or_else(|| self.struct_hover(word))
            }
            _ => None,
        }
    }

    fn generation(&self) -> u64 {
        self.code.functions.len() as u64
    }

    fn usages(&self, word: &str, _kind: Tok, _text: &str) -> Option<Vec<UsageItem>> {
        let name = self
            .code
            .find_name(word)
            .map(|i| self.code.functions[i].name.clone())
            .or_else(|| self.code.symbols.globals.contains_key(word).then(|| word.to_string()))?;
        if !self.code.usages.ready() {
            return None;
        }
        // where a variable is used is only known from the C
        if self.code.c.as_ref().is_some_and(|c| !(c.has_everything() && c.reading().get().is_some())) && !self.code.by_name.contains_key(&name) {
            return None;
        }
        let list = self.code.usages_of(&name).unwrap_or(&[]);
        Some(
            list.iter()
                .filter_map(|u| {
                    let f = self.code.functions.get(u.caller)?;
                    Some(UsageItem {
                        label: if u.line > 0 { format!("{}:{}", f.name, u.line) } else { f.name.clone() },
                        snippet: u.snippet.clone(),
                        target: if u.line > 0 { Target::FunctionLine(f.address, u.line as usize) } else { Target::FunctionCall(f.address, name.clone()) },
                    })
                })
                .collect(),
        )
    }
}

pub struct NutSymbols<'a> {
    pub scripts: &'a ScriptIndex,
    pub code: Option<&'a CodeIndex>,
    pub area: &'a str,
    /// functions of the open text, with lines in that text
    pub local: &'a [FuncMeta],
    pub listing: bool,
}

impl NutSymbols<'_> {
    /// `arg1: Int32, arg2: String` from the call-site index, with `names` for known parameters.
    fn typed_params(&self, name: &str, names: &[&str]) -> Option<String> {
        let stats = self.scripts.call_types.get(name)?;
        Some(stats.typed_params(names))
    }

    /// One note per argument: `arg1 — type: Int32 · values 0–53 · 412 typed call(s)`.
    fn param_notes(&self, name: &str, names: &[&str]) -> Vec<String> {
        let Some(stats) = self.scripts.call_types.get(name) else { return Vec::new() };
        let n = stats.usual_arity().max(names.iter().filter(|n| **n != "...").count());
        (0..n)
            .map(|i| {
                let label = names
                    .get(i)
                    .filter(|n| **n != "...")
                    .map(|s| s.to_string())
                    .unwrap_or(format!("arg{}", i + 1));
                match stats.args.get(i) {
                    Some(a) => format!("{label} \u{2014} {}", a.describe()),
                    None => format!("{label} \u{2014} never passed by the game's scripts"),
                }
            })
            .collect()
    }

    fn native_hover(&self, name: &str, text: &str) -> Option<Hover> {
        let info = self.scripts.native(name)?;
        let addr = parse_hex(&info.address);
        let params = self.typed_params(name, &[]).unwrap_or_else(|| "\u{2026}".into());
        let mut title = format!("{name}({params})");
        let mut doc = info.summary.clone();
        let mut location = info.address.clone();
        if let (Some(code), Some(addr)) = (self.code, addr)
            && let Some(i) = code.find_addr(addr) {
                let f = &code.functions[i];
                title = format!("{name}({params})   \u{2192} {}", f.name);
                if !f.signature.is_empty() {
                    doc = format!("{doc}\n\nC binding: {}", f.signature);
                }
                location = format!("{}  \u{b7}  {}", info.address, f.mode);
            }
        if !info.documented_as.is_empty() {
            doc.push_str(&format!("\nimplementation: {}", info.documented_as));
        }
        if let Some(example) = example_call(text, name) {
            doc.push_str(&format!("\nused here as: {example}"));
        }
        Some(Hover {
            kind: "engine native".into(),
            title,
            doc,
            location,
            target: addr.map(Target::Function),
            others: Vec::new(),
            params: self.param_notes(name, &[]),
        })
    }

    fn local_hover(&self, name: &str, text: &str) -> Option<Hover> {
        let f = self.local.iter().find(|f| f.name == name)?;
        // `//` comment lines right above the definition
        let lines: Vec<&str> = text.lines().collect();
        let mut doc_lines = Vec::new();
        let mut l = f.line.saturating_sub(1);
        while l > 0 {
            let prev = lines.get(l - 1).map(|s| s.trim()).unwrap_or("");
            if let Some(c) = prev.strip_prefix("//") {
                doc_lines.push(c.trim().to_string());
                l -= 1;
            } else {
                break;
            }
        }
        doc_lines.reverse();
        let mut doc = doc_lines.join("\n");
        if !self.listing {
            let calls = local_callers(text, name);
            if !calls.is_empty() {
                let callers: Vec<String> = calls.iter().take(5).map(|(line, c)| format!("{c} (line {line})")).collect();
                if !doc.is_empty() {
                    doc.push_str("\n\n");
                }
                doc.push_str(&format!("{} call site(s) here: {}", calls.len(), callers.join(", ")));
            }
        }
        let others = self.other_defs(name);
        let names: Vec<&str> = f.params.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
        let params = self.typed_params(name, &names).unwrap_or_else(|| f.params.clone());
        Some(Hover {
            kind: "function in this script".into(),
            title: format!("function {}({params})", f.name),
            doc,
            location: format!("line {}", f.line),
            target: Some(Target::Line(f.line)),
            others,
            params: self.param_notes(name, &names),
        })
    }

    fn other_defs(&self, name: &str) -> Vec<(String, Target)> {
        self.scripts
            .defs
            .get(name)
            .map(|v| {
                v.iter()
                    .filter(|(a, _)| a != self.area)
                    .map(|(a, l)| (format!("{a}:{l}"), Target::Script { area: a.clone(), line: *l }))
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl Symbols for NutSymbols<'_> {
    fn refine(&self, word: &str, kind: Tok) -> Tok {
        let bare = word.trim_matches(|c| c == '\'' || c == '"');
        match kind {
            Tok::Ident | Tok::Function | Tok::Constant | Tok::Field | Tok::Global => {
                if self.scripts.native(bare).is_some() {
                    Tok::Native
                } else if self.local.iter().any(|f| f.name == bare) {
                    Tok::Function
                } else {
                    kind
                }
            }
            Tok::String if self.listing => {
                if self.scripts.native(bare).is_some() {
                    Tok::Native
                } else {
                    kind
                }
            }
            other => other,
        }
    }

    fn lookup(&self, word: &str, kind: Tok, text: &str) -> Option<Hover> {
        let bare = word.trim_matches(|c| c == '\'' || c == '"');
        match kind {
            Tok::Mnemonic if self.listing => {
                let (ops, doc) = code_docs::squirrel_opcode(word)?;
                Some(Hover { kind: "opcode".into(), title: format!("{word} {ops}"), doc: doc.into(), ..Default::default() })
            }
            Tok::Keyword | Tok::Builtin => Some(Hover {
                kind: "squirrel".into(),
                title: word.to_string(),
                doc: code_docs::squirrel_word(word)?.into(),
                ..Default::default()
            }),
            Tok::Native => self.native_hover(bare, text),
            Tok::Ident | Tok::Function | Tok::Definition | Tok::Field | Tok::Global | Tok::Constant | Tok::String => {
                if let Some(h) = self.local_hover(bare, text) {
                    return Some(h);
                }
                if let Some(h) = self.native_hover(bare, text) {
                    return Some(h);
                }
                let mut others = self.other_defs(bare);
                if others.is_empty() {
                    return None;
                }
                let (first, target) = others.remove(0);
                let count = self.scripts.xrefs(bare).map(|x| x.count).unwrap_or(0);
                let params = self.typed_params(bare, &[]).unwrap_or_default();
                Some(Hover {
                    kind: "function in another pack".into(),
                    title: format!("function {bare}({params})"),
                    doc: if count > 0 { format!("{count} call site(s) across all scripts") } else { String::new() },
                    location: first,
                    target: Some(target),
                    others,
                    params: self.param_notes(bare, &[]),
                })
            }
            _ => None,
        }
    }

    fn usages(&self, word: &str, _kind: Tok, text: &str) -> Option<Vec<UsageItem>> {
        let bare = word.trim_matches(|c| c == '\'' || c == '"');
        let local = self.local.iter().any(|f| f.name == bare);
        let xref = self.scripts.xrefs(bare);
        if !local && xref.is_none() && self.scripts.native(bare).is_none() {
            return None;
        }
        let lines: Vec<&str> = text.lines().collect();
        let mut out: Vec<UsageItem> = if self.listing {
            Vec::new()
        } else {
            local_callers(text, bare)
                .into_iter()
                .map(|(line, caller)| UsageItem {
                    label: format!("{caller}:{line}"),
                    snippet: lines.get(line - 1).map(|l| l.trim().to_string()).unwrap_or_default(),
                    target: Target::Line(line),
                })
                .collect()
        };
        if let Some(x) = xref {
            for row in x.callers.iter().filter(|r| r.script != self.area) {
                // the caller's definition line in that pack, from the index
                let line = self
                    .scripts
                    .area_meta(&row.script)
                    .and_then(|m| m.functions.iter().find(|f| f.name == row.caller))
                    .map(|f| f.line)
                    .unwrap_or(1);
                out.push(UsageItem {
                    label: format!("{} \u{b7} {}", row.script, row.caller),
                    snippet: String::new(),
                    target: Target::Script { area: row.script.clone(), line },
                });
            }
        }
        Some(out)
    }

    fn completions(&self, prefix: &str, _text: &str) -> Vec<Completion> {
        let ok = |label: &str| match_score(prefix, label).is_some();
        let mut out = Vec::new();
        if self.listing {
            for op in code_docs::SQUIRREL_OPCODES.iter().filter(|o| ok(o)) {
                let (ops, doc) = code_docs::squirrel_opcode(op).unwrap_or(("", ""));
                out.push(Completion {
                    label: op.to_string(),
                    detail: ops.to_string(),
                    doc: doc.to_string(),
                    kind: Some(Tok::Mnemonic),
                    group: 0,
                    ..Default::default()
                });
            }
        }
        for f in self.local.iter().filter(|f| ok(&f.name)) {
            out.push(Completion {
                label: f.name.clone(),
                detail: {
                    let names: Vec<&str> = f.params.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
                    format!("({})", self.typed_params(&f.name, &names).unwrap_or_else(|| f.params.clone()))
                },
                doc: format!("function in this script, line {}", f.line),
                kind: Some(Tok::Function),
                call: (!self.listing).then_some(!f.params.trim().is_empty()),
                group: 1,
            });
        }
        if let Some(meta) = &self.scripts.meta {
            for (name, info) in meta.natives.iter().filter(|(n, _)| ok(n)) {
                let mut doc = info.summary.clone();
                if let (Some(code), Some(addr)) = (self.code, parse_hex(&info.address))
                    && let Some(f) = code.find_addr(addr).map(|i| &code.functions[i])
                        && !f.signature.is_empty() {
                            doc = format!("{doc}\nC binding: {}", f.signature);
                        }
                let detail = match self.typed_params(name, &[]) {
                    Some(p) => format!("({p})  native"),
                    None => format!("native {}", info.address),
                };
                out.push(Completion {
                    label: name.clone(),
                    detail,
                    doc,
                    kind: Some(Tok::Native),
                    call: (!self.listing).then_some(true),
                    group: 2,
                });
            }
        }
        if !self.listing {
            for w in crate::ui::syntax::builtins(crate::ui::Lang::Nut).iter().filter(|w| ok(w)) {
                out.push(Completion {
                    label: w.to_string(),
                    detail: "built-in".into(),
                    doc: code_docs::squirrel_word(w).unwrap_or("").into(),
                    kind: Some(Tok::Builtin),
                    group: 3,
                    ..Default::default()
                });
            }
            for w in crate::ui::syntax::keywords(crate::ui::Lang::Nut).iter().filter(|w| ok(w)) {
                out.push(Completion {
                    label: w.to_string(),
                    detail: "keyword".into(),
                    doc: code_docs::squirrel_word(w).unwrap_or("").into(),
                    kind: Some(Tok::Keyword),
                    group: 4,
                    ..Default::default()
                });
            }
            for (name, defs) in self.scripts.defs.iter().filter(|(n, _)| ok(n)) {
                if self.local.iter().any(|f| &f.name == name) {
                    continue;
                }
                let first = defs.first().map(|(a, l)| format!("{a}:{l}")).unwrap_or_default();
                out.push(Completion {
                    label: name.clone(),
                    detail: if defs.len() == 1 { first.clone() } else { format!("{} packs", defs.len()) },
                    doc: format!("function defined in another pack ({first}); reachable when that table is in scope"),
                    kind: Some(Tok::Function),
                    call: Some(true),
                    group: 5,
                });
            }
        }
        out
    }

    fn generation(&self) -> u64 {
        // the local function list changes as the script is edited
        let mut h: u64 = self.local.len() as u64;
        for f in self.local {
            h = h.wrapping_mul(31).wrapping_add(f.name.len() as u64);
        }
        h ^ self.listing as u64 ^ ((self.scripts.call_types.ready() as u64) << 7)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing_accepts_listing_and_immediates() {
        assert_eq!(parse_hex("#0x336a38"), Some(0x336a38));
        assert_eq!(parse_hex("00184ADC"), Some(0x00184ADC));
        assert_eq!(parse_hex("0x20000018"), None, "outside the executable");
        assert_eq!(parse_hex("r4"), None);
    }

    #[test]
    fn example_call_skips_empty_and_longer_names() {
        let text = "x = MyGetFlag(9);
GetFlag();
y = GetFlag(0, f(1));";
        assert_eq!(example_call(text, "GetFlag").as_deref(), Some("GetFlag(0, f(1))"));
        assert_eq!(example_call(text, "Missing"), None);
    }
}
