//! What the project knows about the program: names, signatures, classes, globals and local variables.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

#[derive(Clone, Debug, Default)]
pub struct Info {
    pub name: String,
    pub signature: String,
    pub summary: String,
    pub evidence: String,
    pub confidence: f64,
    pub thumb: bool,
    pub size: u32,
    pub class: Option<String>,
}

impl Info {
    pub fn is_named(&self) -> bool {
        !is_placeholder(&self.name)
    }
}

pub fn is_placeholder(name: &str) -> bool {
    ["func_", "FUN_", "thunk_FUN_"].iter().any(|p| name.strip_prefix(p).is_some_and(|h| h.len() == 8 && h.bytes().all(|c| c.is_ascii_hexdigit())))
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub class: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Class {
    /// its name in C
    pub kind: String,
    pub fields: HashMap<u32, Field>,
}

#[derive(Clone, Debug)]
pub struct Global {
    pub name: String,
    pub array: bool,
    /// `Foo` or `Foo*`
    pub kind: String,
}

/// Names of local variables, for exactly one text of the decompiler.
#[derive(Clone, Debug, Default)]
pub struct Locals {
    pub text: u64,
    pub names: Vec<(String, String)>,
}

#[derive(Default)]
pub struct Names {
    pub functions: HashMap<u32, Info>,
    pub by_name: HashMap<String, u32>,
    pub classes: HashMap<String, Class>,
    /// C name -> class
    pub kinds: HashMap<String, String>,
    pub globals: HashMap<u32, Global>,
    pub locals: HashMap<u32, Locals>,
}

/// The local names that fit this version of the decompiler (`examples/names.rs` makes the file).
pub const LOCALS: &str = "orchestration/types/merged/c_locals.json";

pub fn address(v: &Value) -> Option<u32> {
    match v {
        Value::String(s) => u32::from_str_radix(s.trim_start_matches("0x"), 16).ok(),
        v => v.as_u64().map(|v| v as u32),
    }
}

pub fn text_hash(s: &str) -> u64 {
    s.bytes().filter(|b| *b != b'\r').fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

impl Names {
    /// What is missing is simply not known.
    pub fn load(root: &Path) -> Names {
        let mut n = Names::default();
        // a project that shares its files with the main one has none of its own
        let main = Some(dqxi_formats::projects::main_of(root)).filter(|_| !root.join(LOCALS).is_file());
        let base = main.as_deref().unwrap_or(root);
        let json = |p: &str| std::fs::read(base.join(p)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or(Value::Null);
        let text = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
        let types = "orchestration/types/merged";
        let (mut list, mut fields, mut functions, mut globals, mut locals) = (String::new(), Value::Null, Value::Null, Value::Null, Value::Null);
        std::thread::scope(|s| {
            s.spawn(|| list = std::fs::read_to_string(root.join("decomp/ghidra/functions_merged.jsonl")).unwrap_or_default());
            s.spawn(|| fields = json(&format!("{types}/fields.json")));
            s.spawn(|| functions = json(&format!("{types}/functions.json")));
            s.spawn(|| globals = json(&format!("{types}/globals.json")));
            s.spawn(|| locals = json(LOCALS));
        });
        for v in list.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
            let Some(at) = address(&v["address"]) else { continue };
            let signature = text(&v, "signature").trim_end_matches(';').to_string();
            n.functions.insert(at, Info {
                name: text(&v, "name"), signature, summary: text(&v, "summary"), evidence: text(&v, "evidence"),
                confidence: v["confidence"].as_f64().unwrap_or(1.0), thumb: v["mode"] == "thumb", size: v["size"].as_u64().unwrap_or(0) as u32, class: None,
            });
        }
        n.by_name = n.functions.iter().map(|(at, i)| (i.name.clone(), *at)).collect();
        let each = |v: &Value| v.as_object().cloned().unwrap_or_default();
        for (name, c) in each(&fields["classes"]) {
            let kind = text(&c, "type");
            let fields = each(&c["fields"]).into_iter().filter_map(|(at, f)| Some((at.parse().ok()?, Field { name: text(&f, "name"), class: f["type_class"].as_str().map(Into::into) }))).collect();
            if !kind.is_empty() {
                n.kinds.insert(kind.clone(), name.clone());
            }
            n.classes.insert(name, Class { kind, fields });
        }
        for f in each(&functions["functions"]).values() {
            if let (Some(at), Some(c)) = (address(&f["address"]), f["class"].as_str()) && let Some(i) = n.functions.get_mut(&at) {
                i.class = Some(c.into());
            }
        }
        for (at, g) in each(&globals["globals"]) {
            if let Some(at) = address(&Value::String(at)) {
                n.globals.insert(at, Global { name: text(&g, "name"), array: g["is_array"] == true, kind: text(&g, "type") });
            }
        }
        for (at, l) in each(&locals["functions"]) {
            let names = each(&l["names"]).into_iter().filter_map(|(a, b)| Some((a, b.as_str()?.to_string()))).collect();
            if let (Some(at), Some(text)) = (address(&Value::String(at)), l["text"].as_str().and_then(|h| u64::from_str_radix(h, 16).ok())) {
                n.locals.insert(at, Locals { text, names });
            }
        }
        n
    }

    pub fn function(&self, at: u32) -> String {
        self.functions.get(&at).filter(|i| i.is_named()).map_or_else(|| crate::program::no_name(at), |i| i.name.clone())
    }
}
