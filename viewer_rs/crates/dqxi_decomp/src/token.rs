//! The decompiler's text in pieces. Only what that text has: no preprocessor, no wide strings.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Word,
    Number,
    /// text and character constants
    Quoted,
    Comment,
    Sign,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    /// the space before it
    pub gap: String,
    pub text: String,
    pub kind: Kind,
}

pub fn split(s: &str) -> Vec<Token> {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let from = i;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let at = i;
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
        let kind = match b.get(i) {
            None => break,
            Some(c @ (b'"' | b'\'')) => {
                i += 1;
                while i < b.len() && b[i] != *c {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                while !s.is_char_boundary(i) {
                    i += 1;
                }
                Kind::Quoted
            }
            Some(b'/') if s[i..].starts_with("/*") => {
                i = s[i..].find("*/").map_or(b.len(), |n| i + n + 2);
                Kind::Comment
            }
            Some(b'/') if s[i..].starts_with("//") => {
                i = s[i..].find('\n').map_or(b.len(), |n| i + n);
                Kind::Comment
            }
            Some(c) if word(*c) => {
                let number = c.is_ascii_digit();
                while i < b.len() && (word(b[i]) || (number && b[i] == b'.')) {
                    i += 1;
                }
                if number { Kind::Number } else { Kind::Word }
            }
            Some(_) => {
                i += if s[i..].starts_with("->") { 2 } else { 1 };
                Kind::Sign
            }
        };
        out.push(Token { gap: s[from..at].to_string(), text: s[at..i].to_string(), kind });
    }
    out
}

pub fn number(s: &str) -> Option<u32> {
    match s.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}
