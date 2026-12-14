//! Squirrel script index (`game_assets/scripts/packs/script/<area>/script.nut`), the read-only
//! `script.decompiled.nut` pseudo-source beside it, and the generated
//! `game_assets/scripts/script_index.json` (function list, native calls, callers).
//!
//! The `.nut` file the game ships is a disassembly listing; `script.decompiled.nut`
//! is the readable form written by `tools/squirrel_decompile.py`. Both are
//! editable in DQXI Studio and both are built back to `script.cnut` by
//! `tools/script_build.py`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;

use super::walk_ext_sized;
use crate::utils::{read_text, Dirs};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Script {
    /// PACK / area name, e.g. `a_010` or `a_010_cs_050x`.
    pub area: String,
    /// The editable disassembly listing (`script.nut`).
    pub path: PathBuf,
    pub size: u64,
}

impl Script {
    /// The readable pseudo-source, when `tools/squirrel_decompile.py --all` ran.
    pub fn source_path(&self) -> Option<PathBuf> {
        decompiled_path(&self.path)
    }
}

/// A script index title the way a person reads it. Titles are written as identifiers
/// (`Cobblestone_Prologue_Departure`, `Scene_Script_p104`); `place` gives the in-game name of an
/// area code (`p104` -> "Altar of Fate") for the titles that are only a code.
///
/// `Cobblestone_Prologue_Departure` -> "Cobblestone · Prologue Departure",
/// `Scene_Script_p104` -> "Altar of Fate · scenes", `Boss_JarDeFrange_c` -> "Boss: Jar de Frange (c)".
pub fn readable_title(title: &str, place: &dyn Fn(&str) -> Option<String>) -> String {
    fn words(part: &str) -> String {
        let mut out = String::new();
        let chars: Vec<char> = part.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            let prev = if i > 0 { Some(chars[i - 1]) } else { None };
            let next = chars.get(i + 1).copied();
            let split = match prev {
                Some(p) => {
                    (c.is_uppercase() && (p.is_lowercase() || (p.is_uppercase() && next.is_some_and(|n| n.is_lowercase()))))
                        || (c.is_ascii_digit() && p.is_alphabetic())
                }
                None => false,
            };
            if split {
                out.push(' ');
            }
            out.push(c);
        }
        out.split(' ')
            .enumerate()
            .map(|(i, w)| match w {
                "Of" | "The" | "De" | "And" | "In" | "To" | "A" if i > 0 => w.to_lowercase(),
                _ => w.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
    let mut parts: Vec<&str> = title.split('_').filter(|p| !p.is_empty()).collect();
    // a trailing one-letter variant (`_c`) reads as "(c)"
    let variant = match parts.last() {
        Some(v) if v.len() == 1 && parts.len() > 1 => {
            let v = v.to_string();
            parts.pop();
            Some(v)
        }
        _ => None,
    };
    let tail = |s: String| match &variant {
        Some(v) => format!("{s} ({v})"),
        None => s,
    };
    // titles that are only a code: name the place
    let coded = |kind: &str, code: &str| -> String {
        match place(code) {
            Some(name) if kind.is_empty() => name,
            Some(name) => format!("{name} \u{b7} {kind}"),
            None if kind.is_empty() => code.to_string(),
            None => {
                let mut k = kind.chars();
                let cap: String = k.next().map(|c| c.to_uppercase().chain(k).collect()).unwrap_or_default();
                format!("{cap} {code}")
            }
        }
    };
    let joined = parts.join("_");
    for (prefix, kind) in [
        ("Scene_Script_", "scenes"),
        ("System_", "system"),
        ("Field_Script_", ""),
        ("Field_Area_", ""),
        ("Battle_Encounter_", "battles"),
    ] {
        if let Some(code) = joined.strip_prefix(prefix)
            && code.chars().any(|c| c.is_ascii_digit())
            && !code.contains(char::is_uppercase)
        {
            return tail(coded(kind, code));
        }
    }
    let (lead, rest): (Option<&str>, &[&str]) = match parts.first() {
        Some(&"Boss") => (Some("Boss: "), &parts[1..]),
        Some(&"Dungeon") | Some(&"Map") => (Some(""), &parts[1..]),
        _ => (None, &parts[..]),
    };
    let rest: Vec<String> = rest.iter().map(|p| if p.chars().all(|c| c.is_ascii_digit()) { p.to_string() } else { words(p) }).collect();
    let body = match lead {
        // "Boss: Tricky Devil", "Heliodor Sewers": one name
        Some(l) => format!("{l}{}", rest.join(" ")),
        // "Cobblestone · Prologue Departure · Cutscene 010": place, then what
        None => match rest.split_first() {
            Some((first, more)) if !more.is_empty() => format!("{first} \u{b7} {}", more.join(" ")),
            Some((first, _)) => first.clone(),
            None => title.to_string(),
        },
    };
    tail(body.replace(" Cutscene ", " \u{b7} cutscene "))
}

/// Tree grouping: `a_010_cs_050x` belongs to `a_010`; a plain area is its own group.
#[cfg(test)]
pub fn group_of(area: &str) -> &str {
    area.split_once("_cs_").map(|(g, _)| g).unwrap_or(area)
}

// ---------------------------------------------------------------------------
// script_index.json (written by `python tools/script_build.py index`)
// ---------------------------------------------------------------------------

#[derive(Clone, Default, Debug, Deserialize)]
#[serde(default)]
pub struct NativeInfo {
    pub address: String,
    pub summary: String,
    pub documented_as: String,
}

#[derive(Clone, Default, Debug, Deserialize)]
#[serde(default)]
pub struct FuncMeta {
    pub name: String,
    pub params: String,
    pub line: usize,
}

#[derive(Clone, Default, Debug, Deserialize)]
#[serde(default)]
pub struct AreaMeta {
    pub lines: usize,
    pub functions: Vec<FuncMeta>,
    pub natives: Vec<String>,
    pub pack: String,
    pub category: String,
    pub title: String,
    pub description: String,
    pub source: String,
}

#[derive(Clone, Default, Debug, Deserialize)]
#[serde(default)]
pub struct Xref {
    pub script: String,
    pub caller: String,
}

#[derive(Clone, Default, Debug, Deserialize)]
#[serde(default)]
pub struct XrefInfo {
    pub count: usize,
    pub defined_in: usize,
    pub callers: Vec<Xref>,
}

#[derive(Clone, Default, Debug, Deserialize)]
#[serde(default)]
pub struct ScriptMeta {
    pub generated: String,
    pub areas: usize,
    pub functions: usize,
    pub natives: HashMap<String, NativeInfo>,
    pub scripts: HashMap<String, AreaMeta>,
    pub xrefs: HashMap<String, XrefInfo>,
}

impl ScriptMeta {
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }
}

#[derive(Clone, Default)]
pub struct ScriptIndex {
    pub items: Vec<Script>,
    /// True once the directory walk has finished (the metadata may still be absent).
    pub ready: bool,
    pub meta: Option<Arc<ScriptMeta>>,
    /// function name -> every (area, line) that defines it, from script_index.json
    pub defs: Arc<HashMap<String, Vec<(String, usize)>>>,
    /// argument types inferred from every call site (built in the background)
    pub call_types: crate::data::script_types::CallTypeIndex,
    cache: HashMap<PathBuf, String>,
}

impl ScriptIndex {
    pub fn ensure(&mut self, dirs: &Dirs) {
        if self.ready {
            return;
        }
        let mut items = Vec::new();
        for (path, size) in walk_ext_sized(&dirs.scripts, &["nut"]) {
            if is_decompiled(&path) {
                continue;
            }
            // Paths are game_assets/scripts/packs/script/<area>/script.nut;
            // the legacy tree is game_scripts/<area>/script.nut. In both cases
            // the PACK name is the parent directory.
            let area = path
                .parent()
                .and_then(|p| p.file_name())
                .map(|c| c.to_string_lossy().into_owned())
                .unwrap_or_default();
            if area.is_empty() {
                continue;
            }
            items.push(Script {
                area,
                size,
                path,
            });
        }
        items.sort_by(|a, b| a.area.cmp(&b.area));
        *self = Self::from_cached(dirs, items);
    }

    pub fn from_cached(dirs: &Dirs, items: Vec<Script>) -> Self {
        let meta = ScriptMeta::load(&dirs.scripts.join("script_index.json")).map(Arc::new);
        let mut defs: HashMap<String, Vec<(String, usize)>> = HashMap::new();
        if let Some(meta) = &meta {
            for (area, info) in &meta.scripts {
                for f in &info.functions {
                    defs.entry(f.name.clone()).or_default().push((area.clone(), f.line));
                }
            }
            for list in defs.values_mut() {
                list.sort();
            }
        }
        let sources: Vec<PathBuf> = items.iter().filter_map(|s| s.source_path()).collect();
        let call_types = crate::data::script_types::CallTypeIndex::start(sources);
        Self {
            items,
            ready: true,
            meta,
            defs: Arc::new(defs),
            call_types,
            cache: HashMap::new(),
        }
    }

    pub fn area_meta(&self, area: &str) -> Option<&AreaMeta> {
        self.meta.as_ref()?.scripts.get(area)
    }

    pub fn native(&self, name: &str) -> Option<&NativeInfo> {
        self.meta.as_ref()?.natives.get(name)
    }

    pub fn xrefs(&self, name: &str) -> Option<&XrefInfo> {
        self.meta.as_ref()?.xrefs.get(name)
    }

    pub fn search(&self, query: &str) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                if q.is_empty() {
                    return true;
                }
                if s.area.to_lowercase().contains(&q) {
                    return true;
                }
                // The generated index carries the human title/category/description;
                // searching "Cobblestone" should find a_010, not only the raw id.
                match self.area_meta(&s.area) {
                    Some(meta) => {
                        meta.title.to_lowercase().contains(&q)
                            || meta.category.to_lowercase().contains(&q)
                            || meta.description.to_lowercase().contains(&q)
                    }
                    None => false,
                }
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn text(&mut self, path: &PathBuf) -> String {
        if let Some(text) = self.cache.get(path) {
            return text.clone();
        }
        let text = read_text(path).unwrap_or_else(|e| format!("// failed to read: {e}"));
        if self.cache.len() > 16 {
            self.cache.clear();
        }
        self.cache.insert(path.clone(), text.clone());
        text
    }

    /// `(name, args, comment)` for every `function name(...)` line of a decompiled file.
    #[cfg(test)]
    pub fn outline_decompiled(&self, text: &str) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        for line in text.lines() {
            let Some(rest) = line.trim_start().strip_prefix("function ") else {
                continue;
            };
            let Some((name, tail)) = rest.split_once('(') else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let args = tail.split_once(')').map(|(a, _)| a.to_string()).unwrap_or_default();
            out.push((name.to_string(), args, String::new()));
        }
        out
    }
}

/// Call sites of `target` inside one decompiled file: `(line, caller)`.
///
/// The caller is the innermost `function Name(...)` whose braces contain the
/// call. This is what the editor shows as "called by" for the selected
/// function; the generated index only has a sample of cross-area callers.
pub fn local_callers(text: &str, target: &str) -> Vec<(usize, String)> {
    let needle = format!("{target}(");
    let mut out = Vec::new();
    let mut stack: Vec<(String, i32)> = Vec::new();
    let mut depth = 0i32;
    let mut current = String::from("<top>");
    for (index, raw) in text.lines().enumerate() {
        let line = raw.split("//").next().unwrap_or("");
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("function ")
            && let Some((name, _)) = rest.split_once('(') {
                let name = name.trim();
                if !name.is_empty() {
                    stack.push((current.clone(), depth));
                    current = name.to_string();
                }
            }
        // A call is `target(` not preceded by an identifier character and not
        // the declaration we just opened.
        let mut from = 0usize;
        while let Some(at) = line[from..].find(&needle) {
            let at = from + at;
            let before = line[..at].chars().last();
            let is_decl = stack.last().is_some() && current == target && at < 64;
            if !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') && !is_decl {
                out.push((index + 1, current.clone()));
                break;
            }
            from = at + needle.len();
        }
        depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
        while let Some((previous, entry_depth)) = stack.last() {
            if depth > *entry_depth {
                break;
            }
            current = previous.clone();
            stack.pop();
        }
    }
    out
}

/// `script.decompiled.nut` is a view of `script.nut`, not a separate script.
pub fn is_decompiled(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".decompiled.nut"))
}

/// The decompiled sibling of a disassembly (`x.nut` -> `x.decompiled.nut`), if it exists.
pub fn decompiled_path(path: &Path) -> Option<PathBuf> {
    let stem = path.file_stem()?.to_str()?;
    let sibling = path.with_file_name(format!("{stem}.decompiled.nut"));
    sibling.is_file().then_some(sibling)
}

#[cfg(test)]
mod tests {

    #[test]
    fn script_titles_read_as_words() {
        let place = |code: &str| (code == "p104").then(|| "Altar of Fate".to_string());
        assert_eq!(super::readable_title("Cobblestone_Prologue_Departure", &place), "Cobblestone \u{b7} Prologue Departure");
        assert_eq!(super::readable_title("Scene_Script_p104", &place), "Altar of Fate \u{b7} scenes");
        assert_eq!(super::readable_title("Scene_Script_p999", &place), "Scenes p999");
        assert_eq!(super::readable_title("Boss_JarDeFrange_c", &place), "Boss: Jar de Frange (c)");
        assert_eq!(super::readable_title("Dungeon_Heliodor_Sewers", &place), "Heliodor Sewers");
        assert_eq!(super::readable_title("Manglegrove_ChurchOfGuidingLight", &place), "Manglegrove \u{b7} Church of Guiding Light");
        assert_eq!(
            super::readable_title("Cobblestone_Prologue_Departure_Cutscene_010", &place),
            "Cobblestone \u{b7} Prologue Departure \u{b7} cutscene 010"
        );
    }
    use super::*;

    #[test]
    fn cutscene_packs_group_under_their_chapter() {
        assert_eq!(group_of("a_010_cs_050x"), "a_010");
        assert_eq!(group_of("a_010"), "a_010");
        assert_eq!(group_of("common"), "common");
    }

    #[test]
    fn local_callers_finds_the_innermost_function() {
        let text = r#"function A(this) {
    f();
    function B(this) {
        g(1);
    }
}
function C(this) {
    A(this);
}
"#;
        assert_eq!(local_callers(text, "A"), vec![(8, "C".to_string())]);
        assert_eq!(local_callers(text, "g"), vec![(4, "B".to_string())]);
    }

    #[test]
    fn search_matches_area_and_human_title() {
        let mut index = ScriptIndex::default();
        index.items = vec![
            Script { area: "a_010".into(), path: PathBuf::from("a_010/script.nut"), size: 1 },
            Script { area: "b001".into(), path: PathBuf::from("b001/script.nut"), size: 1 },
        ];
        let mut scripts = std::collections::HashMap::new();
        scripts.insert(
            "a_010".to_string(),
            AreaMeta {
                title: "Cobblestone_Prologue_Departure".into(),
                category: "Scenarios".into(),
                ..Default::default()
            },
        );
        index.meta = Some(Arc::new(ScriptMeta { scripts, ..Default::default() }));
        assert_eq!(index.search("a_010"), vec![0]);
        assert_eq!(index.search("cobblestone"), vec![0]);
        assert_eq!(index.search("scenarios"), vec![0]);
        assert_eq!(index.search("b001"), vec![1]);
        assert_eq!(index.search("nothing-here").len(), 0);
    }

    #[test]
    fn meta_parses_a_native_and_an_xref() {        let meta: ScriptMeta = serde_json::from_str(
            r#"{
                "generated": "now",
                "natives": {"RegistThread": {"address": "0x0014A778", "summary": "thread registry"}},
                "scripts": {"a_010": {"lines": 10, "functions": [{"name": "StartEvent", "params": "func", "line": 3}], "natives": ["RegistThread"]}},
                "xrefs": {"StartEvent": {"count": 2, "defined_in": 1, "callers": [{"script": "a_010", "caller": "OnBeginScene"}]}}
            }"#,
        )
        .expect("meta");
        assert_eq!(meta.natives["RegistThread"].address, "0x0014A778");
        assert_eq!(meta.scripts["a_010"].functions[0].name, "StartEvent");
        assert_eq!(meta.xrefs["StartEvent"].callers[0].caller, "OnBeginScene");
    }
}
