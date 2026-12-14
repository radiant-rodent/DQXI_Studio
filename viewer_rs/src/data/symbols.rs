//! Named globals (`include/dqxi/globals.h`) and struct types (`include/dqxi/structs.h`)
//! for the code views' hover hints and go-to-definition.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct GlobalSym {
    pub name: String,
    /// `u32 g_x[4]`
    pub decl: String,
    pub address: u32,
    pub doc: String,
    /// 1-based line in globals.h
    pub line: usize,
}

#[derive(Clone, Debug, Default)]
pub struct StructSym {
    pub name: String,
    pub doc: String,
    pub size: String,
    pub line: usize,
    /// the first field lines, as written
    pub fields: Vec<String>,
    pub field_count: usize,
}

#[derive(Default)]
pub struct CSymbols {
    pub globals: HashMap<String, GlobalSym>,
    pub structs: HashMap<String, StructSym>,
    pub globals_path: PathBuf,
    pub structs_path: PathBuf,
}

impl CSymbols {
    pub fn load(include_dir: &Path) -> Self {
        let globals_path = include_dir.join("dqxi").join("globals.h");
        let structs_path = include_dir.join("dqxi").join("structs.h");
        let globals = std::fs::read_to_string(&globals_path).map(|t| parse_globals(&t)).unwrap_or_default();
        let structs = std::fs::read_to_string(&structs_path).map(|t| parse_structs(&t)).unwrap_or_default();
        Self { globals, structs, globals_path, structs_path }
    }
}

/// `extern u32 g_name[4];   /* 0x00782234 conf 0.55: what it is */`
pub fn parse_globals(text: &str) -> HashMap<String, GlobalSym> {
    let mut out = HashMap::new();
    for (index, line) in text.lines().enumerate() {
        let Some(rest) = line.trim_start().strip_prefix("extern ") else { continue };
        let Some((decl, tail)) = rest.split_once(';') else { continue };
        let decl = decl.trim();
        let head = decl.split('[').next().unwrap_or(decl).trim_end();
        let name: String = head
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if name.is_empty() {
            continue;
        }
        let comment = tail
            .trim()
            .strip_prefix("/*")
            .map(|c| c.trim_end().trim_end_matches("*/").trim())
            .unwrap_or("");
        let (meta, doc) = comment.split_once(": ").unwrap_or((comment, ""));
        let address = meta
            .split_whitespace()
            .next()
            .and_then(|a| u32::from_str_radix(a.trim_start_matches("0x"), 16).ok())
            .unwrap_or(0);
        let confidence = meta.split_whitespace().skip_while(|w| *w != "conf").nth(1).unwrap_or("");
        let mut doc = doc.trim().to_string();
        if !confidence.is_empty() {
            doc = format!("{doc}\n(name confidence {confidence})");
        }
        out.insert(
            name.clone(),
            GlobalSym { name, decl: decl.to_string(), address, doc, line: index + 1 },
        );
    }
    out
}

/// `/* Doc */` + `typedef struct Name { ... } Name;   /* sizeof == 0x44 */`
pub fn parse_structs(text: &str) -> HashMap<String, StructSym> {
    let mut out = HashMap::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        let open = line
            .strip_prefix("typedef struct ")
            .or_else(|| line.strip_prefix("struct "))
            .and_then(|r| r.strip_suffix('{'))
            .map(str::trim);
        let Some(name) = open.filter(|n| !n.is_empty() && !n.contains(' ')) else {
            i += 1;
            continue;
        };
        let mut doc = String::new();
        if i > 0 {
            let prev = lines[i - 1].trim();
            if prev.starts_with("/*") {
                doc = prev.trim_start_matches("/*").trim_end_matches("*/").trim().to_string();
            }
        }
        let start = i;
        let mut fields = Vec::new();
        let mut field_count = 0;
        let mut size = String::new();
        i += 1;
        while i < lines.len() {
            let l = lines[i].trim();
            if l.starts_with('}') {
                if let Some(at) = l.find("sizeof ==") {
                    size = l[at + 9..].trim().trim_end_matches("*/").trim().to_string();
                }
                break;
            }
            if !l.is_empty() && !l.starts_with("/*") && !l.starts_with("u8 _pad") {
                field_count += 1;
                if fields.len() < 14 {
                    fields.push(l.to_string());
                }
            }
            i += 1;
        }
        out.insert(
            name.to_string(),
            StructSym { name: name.to_string(), doc, size, line: start + 1, fields, field_count },
        );
        i += 1;
    }
    out
}

/// The leading `/* ... */` block of a source file, with the ` * ` gutters removed.
pub fn leading_comment(text: &str) -> Option<String> {
    let t = text.trim_start();
    let body = t.strip_prefix("/*")?;
    let end = body.find("*/")?;
    let lines: Vec<String> = body[..end]
        .lines()
        .map(|l| {
            let l = l.trim();
            l.strip_prefix("* ").or_else(|| l.strip_prefix('*')).unwrap_or(l).to_string()
        })
        .collect();
    // reflow hard-wrapped paragraphs; a blank line or a `Key:` line starts a new one
    let mut out = String::new();
    for line in &lines {
        let starts_field = line.split_once(':').is_some_and(|(k, _)| !k.is_empty() && k.len() < 14 && !k.contains(' '));
        if line.is_empty() {
            out.push('\n');
        } else if out.is_empty() || out.ends_with('\n') {
            out.push_str(line);
        } else if starts_field {
            out.push('\n');
            out.push_str(line);
        } else {
            out.push(' ');
            out.push_str(line);
        }
        if line.is_empty() {
            out.push('\n');
        }
    }
    let joined = out.trim().to_string();
    (!joined.is_empty()).then_some(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globals_parse_address_and_doc() {
        let g = parse_globals(
            "/* --- Actor --- */\nextern u32 g_actorDefaults[4];      /* 0x00782234 conf 0.55: Default params */\n",
        );
        let s = &g["g_actorDefaults"];
        assert_eq!(s.address, 0x00782234);
        assert_eq!(s.decl, "u32 g_actorDefaults[4]");
        assert!(s.doc.starts_with("Default params"));
        assert_eq!(s.line, 2);
    }

    #[test]
    fn structs_parse_doc_fields_and_size() {
        let s = parse_structs(
            "/* Actor_Action - size 0x704; Base class */\ntypedef struct ActorAction {\n    void* vtable;  /* +0x0000 */\n    u8 _pad_004[0x24];\n    u32 state;\n} ActorAction;   /* sizeof == 0x704 */\n",
        );
        let a = &s["ActorAction"];
        assert_eq!(a.line, 2);
        assert_eq!(a.size, "0x704");
        assert_eq!(a.field_count, 2);
        assert!(a.doc.contains("Base class"));
    }

    #[test]
    fn leading_comment_strips_gutters() {
        let c = leading_comment("/*\n * Foo - does a thing.\n *\n * Signature: void Foo(void)\n */\nvoid Foo(void) {}").unwrap();
        assert_eq!(c, "Foo - does a thing.\n\nSignature: void Foo(void)");
        let c = leading_comment("/*\n * Foo - does a\n * thing.\n *\n * Recovered: R_1.\n * Evidence: one\n * two.\n */").unwrap();
        assert_eq!(c, "Foo - does a thing.\n\nRecovered: R_1.\nEvidence: one two.");
    }
}
