//! Whole-text tokenizer for the code views.
//!
//! Unlike the old per-line colourer this keeps state across lines (block comments,
//! Python triple-quoted strings) and tells calls, fields, globals, constants, registers,
//! mnemonics and addresses apart, so the views can colour them and hover/click on them.

use eframe::egui::Color32;

use crate::theme;
use crate::ui::Lang;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Tok {
    Ident,
    Comment,
    String,
    Number,
    /// a hex literal that looks like an address in the executable (0x00100000..0x00900000)
    Address,
    Keyword,
    Type,
    Preproc,
    /// identifier followed by `(`, or one the symbol table knows is a function
    Function,
    /// the name in a definition (`function Foo(`, `def foo(`, `Foo:` label)
    Definition,
    Field,
    Global,
    Constant,
    Operator,
    Punct,
    Label,
    Register,
    Mnemonic,
    Directive,
    Builtin,
    /// Squirrel name implemented by the engine (from script_index.json)
    Native,
    /// raw instruction bytes in a listing
    Bytes,
    /// JSON object key
    Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    pub kind: Tok,
}

pub fn color(kind: Tok) -> Color32 {
    match kind {
        Tok::Ident => theme::MONO,
        Tok::Comment => theme::COL_COMMENT,
        Tok::String => theme::COL_STRING,
        Tok::Number => theme::COL_NUMBER,
        Tok::Address => theme::COL_ADDR,
        Tok::Keyword => theme::COL_KEYWORD,
        Tok::Type => theme::COL_TYPE,
        Tok::Preproc => theme::COL_PREPROC,
        Tok::Function => theme::COL_FUNC,
        Tok::Definition => theme::COL_DEF,
        Tok::Field => theme::COL_FIELD,
        Tok::Global => theme::COL_GLOBAL,
        Tok::Constant => theme::COL_NUMBER,
        Tok::Operator => theme::COL_OPERATOR,
        Tok::Punct => theme::COL_PUNCT,
        Tok::Label => theme::COL_TYPE,
        Tok::Register => theme::COL_FIELD,
        Tok::Mnemonic => theme::COL_KEYWORD,
        Tok::Directive => theme::COL_PREPROC,
        Tok::Builtin => theme::COL_OPERATOR,
        Tok::Native => theme::COL_ADDR,
        Tok::Bytes => theme::TEXT_FAINT,
        Tok::Key => theme::COL_FIELD,
    }
}

/// Tokens that can carry a hover hint or a definition.
pub fn is_symbol(kind: Tok) -> bool {
    matches!(
        kind,
        Tok::Ident
            | Tok::Function
            | Tok::Definition
            | Tok::Field
            | Tok::Global
            | Tok::Constant
            | Tok::Type
            | Tok::Address
            | Tok::Keyword
            | Tok::Builtin
            | Tok::Native
            | Tok::Mnemonic
            | Tok::Register
            | Tok::Label
            | Tok::Directive
            | Tok::Preproc
            | Tok::String
    )
}

/// Smallest executable address treated as a code/data address.
pub const ADDR_MIN: u64 = 0x0010_0000;
pub const ADDR_MAX: u64 = 0x0090_0000;

fn ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}
fn ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Byte offset of the next char boundary after `i` (for skipping non-ASCII).
fn next_char(text: &str, i: usize) -> usize {
    let mut j = i + 1;
    while j < text.len() && !text.is_char_boundary(j) {
        j += 1;
    }
    j
}

pub fn tokenize(text: &str, lang: Lang) -> Vec<Token> {
    match lang {
        Lang::Plain => Vec::new(),
        Lang::Asm => tokenize_asm(text),
        Lang::NutAsm => tokenize_nut_asm(text),
        _ => tokenize_code(text, lang),
    }
}

fn is_all_caps(word: &str) -> bool {
    word.len() > 1
        && word.bytes().any(|b| b.is_ascii_uppercase())
        && word.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn number_end(bytes: &[u8], i: usize) -> usize {
    let mut j = i;
    if bytes[j] == b'0' && matches!(bytes.get(j + 1), Some(b'x') | Some(b'X')) {
        j += 2;
        while j < bytes.len() && (bytes[j].is_ascii_hexdigit() || bytes[j] == b'_') {
            j += 1;
        }
    } else {
        while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'.' || bytes[j] == b'_') {
            j += 1;
        }
        if j < bytes.len() && matches!(bytes[j], b'e' | b'E') {
            j += 1;
            if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
                j += 1;
            }
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
        }
    }
    while j < bytes.len() && matches!(bytes[j], b'u' | b'U' | b'l' | b'L' | b'f' | b'F') {
        j += 1;
    }
    j
}

fn number_kind(text: &str) -> Tok {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        let hex: String = hex.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        if hex.len() >= 6
            && let Ok(v) = u64::from_str_radix(&hex, 16)
                && (ADDR_MIN..ADDR_MAX).contains(&v) {
                    return Tok::Address;
                }
    }
    Tok::Number
}

fn string_end(bytes: &[u8], i: usize, quote: u8, escapes: bool) -> usize {
    let mut j = i + 1;
    while j < bytes.len() {
        let b = bytes[j];
        if escapes && b == b'\\' {
            j += 2;
            continue;
        }
        if b == quote {
            return j + 1;
        }
        if b == b'\n' {
            return j;
        }
        j += 1;
    }
    bytes.len()
}

pub fn keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::C => C_KEYWORDS,
        Lang::Nut => NUT_KEYWORDS,
        Lang::Python => PY_KEYWORDS,
        Lang::Json => &["true", "false", "null"],
        _ => &[],
    }
}

fn types(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::C => C_TYPES,
        _ => &[],
    }
}

pub fn builtins(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Nut => NUT_BUILTINS,
        Lang::Python => PY_BUILTINS,
        _ => &[],
    }
}

/// C, Squirrel source, Python and JSON.
fn tokenize_code(text: &str, lang: Lang) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0usize;
    let mut line_start = true;
    let kw = keywords(lang);
    let ty = types(lang);
    let bi = builtins(lang);
    let push = |out: &mut Vec<Token>, start: usize, end: usize, kind: Tok| {
        if end > start {
            out.push(Token { start, end, kind });
        }
    };
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            line_start = true;
            i += 1;
            continue;
        }
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            continue;
        }
        let at_line_start = line_start;
        line_start = false;
        // comments
        let slash_comments = matches!(lang, Lang::C | Lang::Nut | Lang::Json);
        if slash_comments && b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let end = text[i..].find('\n').map(|n| i + n).unwrap_or(bytes.len());
            push(&mut out, i, end, Tok::Comment);
            i = end;
            continue;
        }
        if slash_comments && b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let end = text[i + 2..].find("*/").map(|n| i + 2 + n + 2).unwrap_or(bytes.len());
            push(&mut out, i, end, Tok::Comment);
            i = end;
            continue;
        }
        if b == b'#' && matches!(lang, Lang::Python | Lang::Nut) {
            let end = text[i..].find('\n').map(|n| i + n).unwrap_or(bytes.len());
            push(&mut out, i, end, Tok::Comment);
            i = end;
            continue;
        }
        if b == b'#' && lang == Lang::C && at_line_start {
            // preprocessor line, up to a trailing comment; `\` continues it
            let mut end = i;
            loop {
                let line_end = text[end..].find('\n').map(|n| end + n).unwrap_or(bytes.len());
                let body = &text[end..line_end];
                if let Some(c) = body.find("//").or_else(|| body.find("/*")) {
                    end += c;
                    break;
                }
                if body.trim_end().ends_with('\\') && line_end < bytes.len() {
                    end = line_end + 1;
                    continue;
                }
                end = line_end;
                break;
            }
            // `#include <x.h>` / `#include "x.h"`: keep the directive and colour the path
            let directive = &text[i..end];
            if let Some(path_at) = directive.find(['<', '"']) {
                push(&mut out, i, i + path_at, Tok::Preproc);
                push(&mut out, i + path_at, end, Tok::String);
            } else {
                push(&mut out, i, end, Tok::Preproc);
            }
            i = end;
            continue;
        }
        if b == b'@' && lang == Lang::Python {
            let mut j = i + 1;
            while j < bytes.len() && (ident_char(bytes[j]) || bytes[j] == b'.') {
                j += 1;
            }
            push(&mut out, i, j, Tok::Preproc);
            i = j;
            continue;
        }
        // strings
        if lang == Lang::Python && (b == b'"' || b == b'\'') && bytes.get(i + 1) == Some(&b)
            && bytes.get(i + 2) == Some(&b)
        {
            let quote = &text[i..i + 3];
            let end = text[i + 3..].find(quote).map(|n| i + 3 + n + 3).unwrap_or(bytes.len());
            push(&mut out, i, end, Tok::String);
            i = end;
            continue;
        }
        if lang == Lang::Nut && b == b'@' && bytes.get(i + 1) == Some(&b'"') {
            // verbatim string, may span lines; "" is an escaped quote
            let mut j = i + 2;
            while j < bytes.len() {
                if bytes[j] == b'"' {
                    if bytes.get(j + 1) == Some(&b'"') {
                        j += 2;
                        continue;
                    }
                    j += 1;
                    break;
                }
                j += 1;
            }
            push(&mut out, i, j, Tok::String);
            i = j;
            continue;
        }
        if b == b'"' || b == b'\'' {
            let end = string_end(bytes, i, b, true);
            let kind = if lang == Lang::Json && b == b'"' {
                // a key when the next non-space character is ':'
                let rest = text[end..].trim_start_matches([' ', '\t']);
                if rest.starts_with(':') { Tok::Key } else { Tok::String }
            } else {
                Tok::String
            };
            push(&mut out, i, end, kind);
            i = end;
            continue;
        }
        if b.is_ascii_digit() || (b == b'-' && lang == Lang::Json && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let from = if b == b'-' { i + 1 } else { i };
            let end = number_end(bytes, from);
            push(&mut out, i, end, number_kind(&text[from..end]));
            i = end;
            continue;
        }
        if ident_start(b) {
            let mut j = i;
            while j < bytes.len() && ident_char(bytes[j]) {
                j = if bytes[j] >= 0x80 { next_char(text, j) } else { j + 1 };
            }
            let word = &text[i..j];
            let prev = out.last().map(|t| &text[t.start..t.end]);
            let prev_word = out
                .last()
                .filter(|t| matches!(t.kind, Tok::Keyword))
                .map(|t| &text[t.start..t.end]);
            let after = text[j..].trim_start_matches([' ', '\t']);
            let kind = if kw.contains(&word) {
                Tok::Keyword
            } else if ty.contains(&word) {
                Tok::Type
            } else if prev_word.is_some_and(|w| matches!(w, "function" | "def" | "class" | "struct" | "enum" | "union")) {
                if matches!(prev_word, Some("struct" | "enum" | "union" | "class")) && lang == Lang::C {
                    Tok::Type
                } else {
                    Tok::Definition
                }
            } else if matches!(prev, Some(".") | Some("->")) {
                if after.starts_with('(') { Tok::Function } else { Tok::Field }
            } else if bi.contains(&word) {
                Tok::Builtin
            } else if after.starts_with('(') {
                Tok::Function
            } else if word.starts_with("g_") || word.starts_with("maybe_g_") || word.starts_with("DAT_")
                || word.starts_with("PTR_")
            {
                Tok::Global
            } else if lang == Lang::C && (word.ends_with("_t") || word == "code" || word == "undefined"
                || word.starts_with("undefined"))
            {
                Tok::Type
            } else if is_all_caps(word) {
                Tok::Constant
            } else {
                Tok::Ident
            };
            push(&mut out, i, j, kind);
            i = j;
            continue;
        }
        // operators and punctuation, one token per bracket so they can be matched
        if b == b'-' && bytes.get(i + 1) == Some(&b'>') {
            push(&mut out, i, i + 2, Tok::Punct);
            i += 2;
            continue;
        }
        if b == b'<' && bytes.get(i + 1) == Some(&b'-') && lang == Lang::Nut {
            push(&mut out, i, i + 2, Tok::Operator);
            i += 2;
            continue;
        }
        if b"+-*/%=<>!&|^~?:".contains(&b) {
            let mut j = i + 1;
            while j < bytes.len() && b"+-*/%=<>!&|^~".contains(&bytes[j]) && j - i < 3 {
                // stop before a comment start
                if bytes[j] == b'/' && matches!(bytes.get(j + 1), Some(b'/') | Some(b'*')) {
                    break;
                }
                j += 1;
            }
            push(&mut out, i, j, Tok::Operator);
            i = j;
            continue;
        }
        if b < 0x80 {
            push(&mut out, i, i + 1, Tok::Punct);
            i += 1;
        } else {
            i = next_char(text, i);
        }
    }
    out
}

fn is_register(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    if matches!(w.as_str(), "sp" | "lr" | "pc" | "ip" | "fp" | "sl" | "sb" | "cpsr" | "spsr" | "apsr" | "fpscr"
        | "cpsr_c" | "cpsr_f" | "cpsr_fc" | "apsr_nzcv")
    {
        return true;
    }
    let (head, num) = w.split_at(1.min(w.len()));
    matches!(head, "r" | "s" | "d" | "q" | "c" | "p")
        && !num.is_empty()
        && num.len() <= 2
        && num.bytes().all(|b| b.is_ascii_digit())
}

/// ARM assembly: GNU `.s` files and the `ADDRESS  BYTES  insn` listings of tools/code_edit.py.
fn tokenize_asm(text: &str) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let base = offset;
        offset += line.len();
        let lb = line.as_bytes();
        let mut i = 0usize;
        // listing prefix: 8 hex digits (address), then the instruction bytes
        let hex_run = |from: usize| -> usize {
            let mut j = from;
            while j < lb.len() && lb[j].is_ascii_hexdigit() {
                j += 1;
            }
            j
        };
        let mut mnemonic_seen = false;
        let first = hex_run(0);
        if first == 8 && lb.get(8).is_some_and(|b| *b == b' ' || *b == b'\t') {
            out.push(Token { start: base, end: base + 8, kind: Tok::Address });
            i = 8;
            while i < lb.len() && (lb[i] == b' ' || lb[i] == b'\t') {
                i += 1;
            }
            let end = hex_run(i);
            if matches!(end - i, 4 | 8) && lb.get(end).is_some_and(|b| *b == b' ' || *b == b'\t') {
                out.push(Token { start: base + i, end: base + end, kind: Tok::Bytes });
                i = end;
            }
        }
        while i < lb.len() {
            let b = lb[i];
            if b == b'\n' || b == b' ' || b == b'\t' || b == b'\r' {
                i += 1;
                continue;
            }
            if b == b'@' || b == b';' || (b == b'/' && lb.get(i + 1) == Some(&b'/')) {
                let end = line.trim_end_matches(['\n', '\r']).len();
                out.push(Token { start: base + i, end: base + end.max(i), kind: Tok::Comment });
                break;
            }
            if b == b'"' || b == b'\'' {
                let end = string_end(lb, i, b, true);
                out.push(Token { start: base + i, end: base + end, kind: Tok::String });
                i = end;
                continue;
            }
            if b == b'#' || b.is_ascii_digit() || (b == b'-' && lb.get(i + 1).is_some_and(u8::is_ascii_digit)) {
                let mut from = i;
                if b == b'#' {
                    from += 1;
                }
                if lb.get(from) == Some(&b'-') {
                    from += 1;
                }
                if from < lb.len() && lb[from].is_ascii_digit() {
                    let end = number_end(lb, from);
                    let kind = number_kind(&line[from..end]);
                    out.push(Token { start: base + i, end: base + end, kind });
                    i = end;
                } else {
                    out.push(Token { start: base + i, end: base + i + 1, kind: Tok::Punct });
                    i += 1;
                }
                continue;
            }
            if ident_start(b) || b == b'.' || b == b'$' {
                let mut j = i + 1;
                while j < lb.len() && (ident_char(lb[j]) || lb[j] == b'.' || lb[j] == b'$') {
                    j += 1;
                }
                let word = &line[i..j];
                let kind = if lb.get(j) == Some(&b':') {
                    j += 1;
                    Tok::Label
                } else if word.starts_with('.') && !mnemonic_seen {
                    mnemonic_seen = true;
                    Tok::Directive
                } else if !mnemonic_seen {
                    mnemonic_seen = true;
                    Tok::Mnemonic
                } else if is_register(word) {
                    Tok::Register
                } else if matches!(word.to_ascii_lowercase().as_str(), "lsl" | "lsr" | "asr" | "ror" | "rrx") {
                    Tok::Mnemonic
                } else {
                    Tok::Function
                };
                out.push(Token { start: base + i, end: base + j, kind });
                i = j;
                continue;
            }
            if b < 0x80 {
                let kind = if b"+-*!^=".contains(&b) { Tok::Operator } else { Tok::Punct };
                out.push(Token { start: base + i, end: base + i + 1, kind });
                i += 1;
            } else {
                i = next_char(line, i);
            }
        }
    }
    let _ = bytes;
    out
}

/// The annotated Squirrel bytecode listing (`script.nut`).
fn tokenize_nut_asm(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let base = offset;
        offset += line.len();
        let lb = line.as_bytes();
        let mut i = 0usize;
        let mut after_index = false;
        let mut prev_function = false;
        while i < lb.len() {
            let b = lb[i];
            if b == b'\n' || b == b' ' || b == b'\t' || b == b'\r' {
                i += 1;
                continue;
            }
            if b == b'/' && lb.get(i + 1) == Some(&b'/') {
                let end = line.trim_end_matches(['\n', '\r']).len();
                out.push(Token { start: base + i, end: base + end.max(i), kind: Tok::Comment });
                // keep the quoted literal names inside `// lit: 'Name'` clickable
                let comment = &line[i..end.max(i)];
                let mut k = 0;
                while let Some(q) = comment[k..].find('\'') {
                    let s = k + q;
                    let Some(e) = comment[s + 1..].find('\'') else { break };
                    let e = s + 1 + e + 1;
                    out.push(Token { start: base + i + s, end: base + i + e, kind: Tok::String });
                    k = e;
                }
                break;
            }
            if b == b'/' && lb.get(i + 1) == Some(&b'*') {
                let end = line[i..].find("*/").map(|n| i + n + 2).unwrap_or(lb.len());
                out.push(Token { start: base + i, end: base + end, kind: Tok::Comment });
                i = end;
                continue;
            }
            if b == b'[' && !after_index {
                // instruction index `[  12]`
                let end = line[i..].find(']').map(|n| i + n + 1).unwrap_or(i + 1);
                out.push(Token { start: base + i, end: base + end, kind: Tok::Bytes });
                after_index = true;
                i = end;
                continue;
            }
            if b == b'\'' || b == b'"' {
                let end = string_end(lb, i, b, true);
                let kind = if prev_function { Tok::Definition } else { Tok::String };
                prev_function = false;
                out.push(Token { start: base + i, end: base + end, kind });
                i = end;
                continue;
            }
            if b.is_ascii_digit() || (b == b'-' && lb.get(i + 1).is_some_and(u8::is_ascii_digit)) {
                let from = if b == b'-' { i + 1 } else { i };
                let end = number_end(lb, from);
                out.push(Token { start: base + i, end: base + end, kind: number_kind(&line[from..end]) });
                i = end;
                continue;
            }
            if ident_start(b) {
                let mut j = i;
                while j < lb.len() && ident_char(lb[j]) {
                    j += 1;
                }
                let word = &line[i..j];
                prev_function = word == "function";
                let kind = if word == "function" {
                    Tok::Keyword
                } else if is_all_caps(word) {
                    Tok::Mnemonic
                } else {
                    Tok::Ident
                };
                out.push(Token { start: base + i, end: base + j, kind });
                i = j;
                continue;
            }
            if b < 0x80 {
                out.push(Token { start: base + i, end: base + i + 1, kind: Tok::Punct });
                i += 1;
            } else {
                i = next_char(line, i);
            }
        }
    }
    out
}

/// Index of the token containing byte `at` (tokens are sorted and disjoint).
pub fn token_at(tokens: &[Token], at: usize) -> Option<usize> {
    let i = tokens.partition_point(|t| t.end <= at);
    tokens.get(i).filter(|t| t.start <= at && at < t.end).map(|_| i)
}

/// The bracket matching the bracket token `index`, skipping comments and strings
/// (brackets inside them are not tokens of kind Punct).
pub fn matching_bracket(text: &str, tokens: &[Token], index: usize) -> Option<usize> {
    let t = tokens.get(index)?;
    if t.kind != Tok::Punct || t.end - t.start != 1 {
        return None;
    }
    let c = text.as_bytes()[t.start];
    let (open, close, forward) = match c {
        b'(' => (b'(', b')', true),
        b'[' => (b'[', b']', true),
        b'{' => (b'{', b'}', true),
        b')' => (b'(', b')', false),
        b']' => (b'[', b']', false),
        b'}' => (b'{', b'}', false),
        _ => return None,
    };
    let mut depth = 0i32;
    let check = |i: usize, depth: &mut i32| -> bool {
        let t = &tokens[i];
        if t.kind != Tok::Punct || t.end - t.start != 1 {
            return false;
        }
        let b = text.as_bytes()[t.start];
        if b == open {
            *depth += if forward { 1 } else { -1 };
        } else if b == close {
            *depth += if forward { -1 } else { 1 };
        }
        *depth == 0
    };
    if forward {
        for i in index..tokens.len() {
            if check(i, &mut depth) {
                return Some(i);
            }
        }
    } else {
        for i in (0..=index).rev() {
            if check(i, &mut depth) {
                return Some(i);
            }
        }
    }
    None
}

const C_KEYWORDS: &[&str] = &[
    "if", "else", "for", "while", "do", "return", "goto", "switch", "case", "default", "break",
    "continue", "struct", "union", "enum", "typedef", "static", "const", "volatile", "extern",
    "inline", "sizeof", "register", "restrict", "NULL", "true", "false", "__thiscall", "__cdecl",
    "__stdcall", "__fastcall",
];
const C_TYPES: &[&str] = &[
    "void", "u8", "u16", "u32", "u64", "s8", "s16", "s32", "s64", "f32", "f64", "int", "long",
    "short", "char", "float", "double", "unsigned", "signed", "bool", "byte", "word", "dword",
    "qword", "uint", "ushort", "ulong", "uchar", "longlong", "ulonglong", "float10", "BOOL",
    "vu8", "vu16", "vu32", "vs8", "vs16", "vs32",
];
const NUT_KEYWORDS: &[&str] = &[
    "if", "else", "for", "foreach", "in", "while", "do", "return", "switch", "case", "default",
    "break", "continue", "function", "local", "class", "extends", "constructor", "this", "base",
    "null", "true", "false", "typeof", "instanceof", "clone", "delete", "delegate", "resume",
    "yield", "try", "catch", "throw", "static", "enum", "const", "vargc", "vargv", "parent",
];
const NUT_BUILTINS: &[&str] = &[
    "newthread", "getroottable", "setroottable", "getconsttable", "setconsttable", "print",
    "assert", "suspend", "array", "seterrorhandler", "setdebughook", "getstackinfos", "compilestring",
    "collectgarbage", "type", "len", "tostring", "tointeger", "tofloat", "tochar", "slice", "find",
    "call", "acall", "pcall", "wakeup", "getstatus", "rawget", "rawset", "rawin", "append", "push",
    "pop", "top", "insert", "remove", "resize", "sort", "reverse", "weakref", "getinfos", "bindenv",
];
const PY_KEYWORDS: &[&str] = &[
    "def", "class", "if", "elif", "else", "for", "while", "return", "import", "from", "as",
    "with", "lambda", "None", "True", "False", "not", "and", "or", "in", "is", "pass", "yield",
    "raise", "try", "except", "finally", "global", "nonlocal", "assert", "del", "break",
    "continue", "async", "await", "match", "case", "self",
];
const PY_BUILTINS: &[&str] = &[
    "print", "len", "range", "enumerate", "zip", "open", "int", "str", "bytes", "bytearray",
    "list", "dict", "set", "tuple", "float", "bool", "isinstance", "sorted", "min", "max", "sum",
    "any", "all", "map", "filter", "hex", "ord", "chr", "repr", "super", "getattr", "setattr",
    "hasattr", "iter", "next", "abs", "round", "object", "type", "Exception", "ValueError",
    "KeyError", "OSError", "RuntimeError", "memoryview",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str, lang: Lang) -> Vec<(String, Tok)> {
        tokenize(text, lang)
            .into_iter()
            .map(|t| (text[t.start..t.end].to_string(), t.kind))
            .collect()
    }

    fn kind_of(text: &str, lang: Lang, word: &str) -> Tok {
        kinds(text, lang).into_iter().find(|(w, _)| w == word).map(|(_, k)| k).unwrap()
    }

    #[test]
    fn c_block_comments_span_lines() {
        let text = "/* one\n two */ int x;";
        let toks = kinds(text, Lang::C);
        assert_eq!(toks[0], ("/* one\n two */".to_string(), Tok::Comment));
        assert_eq!(toks[1].1, Tok::Type);
    }

    #[test]
    fn c_calls_fields_globals_addresses() {
        let text = "p = func_00336A38(id,&g_x,0x20000018);\n p->f_99 = 0; q.y = 0x00184ADC;";
        assert_eq!(kind_of(text, Lang::C, "func_00336A38"), Tok::Function);
        assert_eq!(kind_of(text, Lang::C, "g_x"), Tok::Global);
        assert_eq!(kind_of(text, Lang::C, "0x20000018"), Tok::Number);
        assert_eq!(kind_of(text, Lang::C, "f_99"), Tok::Field);
        assert_eq!(kind_of(text, Lang::C, "y"), Tok::Field);
        assert_eq!(kind_of(text, Lang::C, "0x00184ADC"), Tok::Address);
        assert_eq!(kind_of(text, Lang::C, "->"), Tok::Punct);
    }

    #[test]
    fn c_preprocessor_and_strings() {
        let text = "#include \"dqxi.h\"\nchar *s = \"a\\\"b\"; // done";
        let toks = kinds(text, Lang::C);
        assert_eq!(toks[0], ("#include ".to_string(), Tok::Preproc));
        assert_eq!(toks[1], ("\"dqxi.h\"".to_string(), Tok::String));
        assert!(toks.iter().any(|(w, k)| w == "\"a\\\"b\"" && *k == Tok::String));
        assert_eq!(toks.last().unwrap().1, Tok::Comment);
    }

    #[test]
    fn squirrel_definitions_and_verbatim_strings() {
        let text = "function StartEvent(func) {\n g <- @\"a\nb\"; RegistThread(\"g\", func); }";
        assert_eq!(kind_of(text, Lang::Nut, "StartEvent"), Tok::Definition);
        assert_eq!(kind_of(text, Lang::Nut, "RegistThread"), Tok::Function);
        assert_eq!(kind_of(text, Lang::Nut, "<-"), Tok::Operator);
        assert_eq!(kind_of(text, Lang::Nut, "@\"a\nb\""), Tok::String);
    }

    #[test]
    fn arm_listing_prefix_and_operands() {
        let text = "00184B00  ccc706eb  bl #0x336a38\n00184ADC  70402de9  push {r4, lr} ; save\nloop:\n  .word 5\n";
        let toks = kinds(text, Lang::Asm);
        assert_eq!(toks[0], ("00184B00".to_string(), Tok::Address));
        assert_eq!(toks[1], ("ccc706eb".to_string(), Tok::Bytes));
        assert_eq!(toks[2], ("bl".to_string(), Tok::Mnemonic));
        assert_eq!(toks[3], ("#0x336a38".to_string(), Tok::Address));
        assert_eq!(kind_of(text, Lang::Asm, "r4"), Tok::Register);
        assert_eq!(kind_of(text, Lang::Asm, "lr"), Tok::Register);
        assert_eq!(kind_of(text, Lang::Asm, "; save"), Tok::Comment);
        assert_eq!(kind_of(text, Lang::Asm, "loop:"), Tok::Label);
        assert_eq!(kind_of(text, Lang::Asm, ".word"), Tok::Directive);
    }

    #[test]
    fn squirrel_listing() {
        let text = "function 'StartEvent'('this') {\n  [   2] LOAD  3  1  0  0  // lit: 'StartEvent'\n";
        let toks = kinds(text, Lang::NutAsm);
        assert_eq!(toks[1], ("'StartEvent'".to_string(), Tok::Definition));
        assert_eq!(kind_of(text, Lang::NutAsm, "LOAD"), Tok::Mnemonic);
        assert_eq!(kind_of(text, Lang::NutAsm, "[   2]"), Tok::Bytes);
        let lits: Vec<_> = toks.iter().filter(|(w, k)| w == "'StartEvent'" && *k == Tok::String).collect();
        assert_eq!(lits.len(), 1, "the literal name inside the comment stays clickable");
    }

    #[test]
    fn json_keys_and_python() {
        assert_eq!(kind_of("{\"a\": \"b\"}", Lang::Json, "\"a\""), Tok::Key);
        assert_eq!(kind_of("{\"a\": \"b\"}", Lang::Json, "\"b\""), Tok::String);
        let py = "def foo(x):\n    \"\"\"doc\n    more\"\"\"\n    return len(x)  # c";
        assert_eq!(kind_of(py, Lang::Python, "foo"), Tok::Definition);
        assert_eq!(kind_of(py, Lang::Python, "len"), Tok::Builtin);
        assert!(kinds(py, Lang::Python).iter().any(|(w, k)| w.starts_with("\"\"\"doc") && *k == Tok::String));
    }

    #[test]
    fn brackets_match_and_skip_strings() {
        let text = "f(a, \")\", g(b))";
        let toks = tokenize(text, Lang::C);
        let open = toks.iter().position(|t| &text[t.start..t.end] == "(").unwrap();
        let close = matching_bracket(text, &toks, open).unwrap();
        assert_eq!(toks[close].start, text.len() - 1);
        assert_eq!(matching_bracket(text, &toks, close), Some(open));
    }

    #[test]
    fn non_ascii_text_does_not_panic() {
        let text = "// 日本語\nlocal s = \"テスト\"; x = ä + 1;";
        let toks = tokenize(text, Lang::Nut);
        for t in toks {
            assert!(text.is_char_boundary(t.start) && text.is_char_boundary(t.end));
        }
    }
}
