//! IntelliJ-style Ctrl+Click: on a use, go to the declaration; on a declaration, list the uses.
//!
//! Works on the token stream of one document. Local variables and parameters are resolved here
//! (Squirrel `local x`, function parameters, `foreach` variables; C locals and parameters);
//! functions and globals across files come from the panel's symbol table.

use crate::ui::syntax::{Tok, Token};
use crate::ui::Lang;

fn piece<'a>(text: &'a str, t: &Token) -> &'a str {
    &text[t.start..t.end]
}

fn is_name(kind: Tok) -> bool {
    matches!(kind, Tok::Ident | Tok::Constant | Tok::Global | Tok::Function | Tok::Native)
}

/// Is token `i` the declaration of a local variable or parameter?
pub fn is_local_declaration(text: &str, toks: &[Token], lang: Lang, i: usize) -> bool {
    let Some(t) = toks.get(i) else { return false };
    if !is_name(t.kind) && t.kind != Tok::Type {
        return false;
    }
    match lang {
        Lang::Nut => nut_declares(text, toks, i),
        Lang::C => c_declares(text, toks, i),
        _ => false,
    }
}

fn nut_declares(text: &str, toks: &[Token], i: usize) -> bool {
    if i == 0 {
        return false;
    }
    let prev = piece(text, &toks[i - 1]);
    if prev == "local" {
        return true;
    }
    // `local a, b` / `local a = 1, b = 2` (only at the outermost level of the statement)
    // and parameter / foreach lists: walk back to the opening bracket of this list
    let mut depth = 0i32;
    let mut k = i;
    while k > 0 {
        k -= 1;
        let p = piece(text, &toks[k]);
        match p {
            ")" | "]" | "}" => depth += 1,
            "(" | "[" | "{" => {
                if depth == 0 {
                    if p != "(" {
                        return false;
                    }
                    let before = k.checked_sub(1).map(|b| (toks[b].kind, piece(text, &toks[b])));
                    return match before {
                        // function Name(a, b) / function(a, b)
                        Some((Tok::Definition, _)) | Some((Tok::Keyword, "function")) => true,
                        // foreach (k, v in container): only the names before `in`
                        Some((Tok::Keyword, "foreach")) => {
                            !toks[k + 1..i].iter().any(|t| piece(text, t) == "in")
                        }
                        Some((Tok::Keyword, "catch")) => true,
                        _ => false,
                    };
                }
                depth -= 1;
            }
            ";" if depth == 0 => return false,
            "local" if depth == 0 => {
                // inside a `local` statement: a declared name follows `local` or a top-level comma
                return matches!(piece(text, &toks[i - 1]), ",");
            }
            _ => {}
        }
    }
    false
}

fn c_declares(text: &str, toks: &[Token], i: usize) -> bool {
    let next = toks.get(i + 1).map(|t| piece(text, t)).unwrap_or("");
    if !matches!(next, ";" | "," | ")" | "[" | "=") {
        return false;
    }
    // skip pointer stars
    let mut k = i;
    while k > 0 && piece(text, &toks[k - 1]).chars().all(|c| c == '*') {
        k -= 1;
    }
    let Some(ty) = k.checked_sub(1).map(|b| &toks[b]) else { return false };
    match ty.kind {
        Tok::Type => true,
        Tok::Ident | Tok::Constant => {
            // an unknown type name: it must start the declaration (`Foo* p`, `(Foo* self, ...)`)
            let before = k.checked_sub(2).map(|b| piece(text, &toks[b]));
            let line_start = text[..ty.start].rfind('\n').map(|n| n + 1).unwrap_or(0);
            let first_on_line = text[line_start..ty.start].trim().is_empty();
            first_on_line || matches!(before, Some("(" | "," | "const" | "struct"))
        }
        _ => false,
    }
}

/// End (byte) of the scope a local declaration at token `i` is visible in.
fn scope_end(text: &str, toks: &[Token], lang: Lang, i: usize) -> usize {
    if lang != Lang::Nut {
        return text.len(); // one function per readable C file
    }
    let param = piece(text, &toks[i.saturating_sub(1)]) != "local";
    let mut depth = 0i32;
    let mut entered = false;
    for t in &toks[i + 1..] {
        match piece(text, t) {
            "{" => {
                depth += 1;
                entered = true;
            }
            "}" => {
                depth -= 1;
                if depth < 0 || (param && entered && depth == 0) {
                    return t.end;
                }
            }
            _ => {}
        }
    }
    text.len()
}

/// The local declaration a use at token `i` refers to (token index), if any.
pub fn declaration_of(text: &str, toks: &[Token], lang: Lang, i: usize) -> Option<usize> {
    let t = toks.get(i)?;
    if !is_name(t.kind) || is_member(text, toks, i) {
        return None;
    }
    let word = piece(text, t);
    match lang {
        Lang::Nut => (0..i).rev().take(20_000).find(|&k| {
            piece(text, &toks[k]) == word && nut_declares(text, toks, k) && scope_end(text, toks, lang, k) >= t.end
        }),
        Lang::C => (0..toks.len()).find(|&k| k != i && piece(text, &toks[k]) == word && c_declares(text, toks, k)),
        _ => None,
    }
}

/// `a.b` / `a->b`: `b` is a member, never a local.
fn is_member(text: &str, toks: &[Token], i: usize) -> bool {
    i > 0 && matches!(piece(text, &toks[i - 1]), "." | "->")
}

/// Uses of the local declared at token `decl` (token indices, the declaration excluded).
pub fn local_usages(text: &str, toks: &[Token], lang: Lang, decl: usize) -> Vec<usize> {
    let word = piece(text, &toks[decl]);
    let end = scope_end(text, toks, lang, decl);
    let from = if lang == Lang::C { 0 } else { decl + 1 };
    (from..toks.len())
        .take_while(|&k| toks[k].start < end)
        .filter(|&k| k != decl && piece(text, &toks[k]) == word && !is_member(text, toks, k))
        .filter(|&k| !is_local_declaration(text, toks, lang, k))
        // a name re-declared in an inner scope belongs to that declaration
        .filter(|&k| lang != Lang::Nut || declaration_of(text, toks, lang, k) == Some(decl))
        .collect()
}

/// Is token `i` the definition of a function or global this file declares
/// (Squirrel `function Name(`, the C function's own signature, an `extern` in a header)?
pub fn is_symbol_declaration(text: &str, toks: &[Token], lang: Lang, i: usize) -> bool {
    let Some(t) = toks.get(i) else { return false };
    if t.kind == Tok::Definition {
        return true;
    }
    if lang != Lang::C || !is_name(t.kind) {
        return false;
    }
    let line_start = text[..t.start].rfind('\n').map(|n| n + 1).unwrap_or(0);
    let line = &text[line_start..];
    let line = &line[..line.find('\n').unwrap_or(line.len())];
    let top_level = !line.starts_with([' ', '\t', '{', '}', '/', '*', '#']);
    let next = toks.get(i + 1).map(|n| piece(text, n)).unwrap_or("");
    (top_level && next == "(" && !line.trim_end().ends_with(';')) || line.trim_start().starts_with("extern ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::syntax::tokenize;

    fn find(text: &str, toks: &[Token], word: &str, nth: usize) -> usize {
        toks.iter().enumerate().filter(|(_, t)| &text[t.start..t.end] == word).nth(nth).unwrap().0
    }

    #[test]
    fn squirrel_locals_params_and_shadowing() {
        let text = "function F(a, b) {\n  local x = a;\n  if (b) {\n    local x = 2;\n    G(x);\n  }\n  return x + a;\n}\nfunction H() { return a; }";
        let toks = tokenize(text, Lang::Nut);
        let a_param = find(text, &toks, "a", 0);
        let x_outer = find(text, &toks, "x", 0);
        let x_inner = find(text, &toks, "x", 1);
        assert!(is_local_declaration(text, &toks, Lang::Nut, a_param));
        assert!(is_local_declaration(text, &toks, Lang::Nut, x_outer));
        assert!(!is_local_declaration(text, &toks, Lang::Nut, find(text, &toks, "x", 2)));
        assert_eq!(declaration_of(text, &toks, Lang::Nut, find(text, &toks, "x", 2)), Some(x_inner), "G(x) sees the inner x");
        assert_eq!(declaration_of(text, &toks, Lang::Nut, find(text, &toks, "x", 3)), Some(x_outer), "return x sees the outer x");
        assert_eq!(declaration_of(text, &toks, Lang::Nut, find(text, &toks, "a", 3)), None, "H's a is out of F's scope");
        let uses: Vec<usize> = local_usages(text, &toks, Lang::Nut, x_outer);
        assert_eq!(uses, vec![find(text, &toks, "x", 3)]);
        assert_eq!(local_usages(text, &toks, Lang::Nut, a_param).len(), 2);
        assert!(is_symbol_declaration(text, &toks, Lang::Nut, find(text, &toks, "F", 0)));
    }

    #[test]
    fn squirrel_foreach_and_multi_local() {
        let text = "foreach (k, v in t) { f(k, v); }\nlocal p = 1, q = 2;\ng(q);";
        let toks = tokenize(text, Lang::Nut);
        assert!(is_local_declaration(text, &toks, Lang::Nut, find(text, &toks, "v", 0)));
        assert!(!is_local_declaration(text, &toks, Lang::Nut, find(text, &toks, "t", 0)));
        assert_eq!(declaration_of(text, &toks, Lang::Nut, find(text, &toks, "q", 1)), Some(find(text, &toks, "q", 0)));
    }

    #[test]
    fn c_locals_params_and_signature() {
        let text = "int Foo(FieldManager* self, u32 arg2)\n{\n  u32 *ptr;\n  u8 buf [20];\n  ptr = self->f_10 + arg2;\n  Bar(buf, ptr);\n}\n";
        let toks = tokenize(text, Lang::C);
        let self_decl = find(text, &toks, "self", 0);
        assert!(is_local_declaration(text, &toks, Lang::C, self_decl));
        assert!(is_local_declaration(text, &toks, Lang::C, find(text, &toks, "ptr", 0)));
        assert!(is_local_declaration(text, &toks, Lang::C, find(text, &toks, "buf", 0)));
        assert!(!is_local_declaration(text, &toks, Lang::C, find(text, &toks, "ptr", 1)));
        assert_eq!(declaration_of(text, &toks, Lang::C, find(text, &toks, "self", 1)), Some(self_decl));
        assert_eq!(declaration_of(text, &toks, Lang::C, find(text, &toks, "f_10", 0)), None, "fields are not locals");
        assert_eq!(local_usages(text, &toks, Lang::C, find(text, &toks, "ptr", 0)).len(), 2);
        assert!(is_symbol_declaration(text, &toks, Lang::C, find(text, &toks, "Foo", 0)));
        assert!(!is_symbol_declaration(text, &toks, Lang::C, find(text, &toks, "Bar", 0)));
    }
}
