//! The readable code of one project: the program as the mod has it, and as it was before.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime};

use dqxi_formats::merge_code::is_replaced;
use dqxi_formats::{codebin, code_edit, game_version};

use crate::engine::{Engine, Look};
use crate::names::{Names, text_hash};
use crate::program::{self, Call, Func};
use crate::readable::{self, Source};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Which {
    /// the untouched game
    Game,
    /// the game version the mod is made on, such as a translation
    Before,
    /// with the mod
    Now,
    /// the mod that is being added, alone
    Theirs,
    /// both mods, with what was chosen so far
    Merged,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Text {
    Ready(Arc<str>),
    Working(Instant),
    Failed(String),
}

/// The names, which take a moment to read. Shared by all programs.
#[derive(Clone, Default)]
pub struct Shared(Arc<OnceLock<Names>>);

impl Shared {
    pub fn load(root: &Path) -> Shared {
        let s = Shared::default();
        let (cell, root) = (s.0.clone(), root.to_path_buf());
        std::thread::spawn(move || _ = cell.set(Names::load(&root)));
        s
    }
    pub fn get(&self) -> Option<&Names> {
        self.0.get()
    }
    pub fn wait(&self) -> &Names {
        self.0.wait()
    }
}

/// Where the code of each program is.
pub fn code_path(root: &Path, which: Which) -> PathBuf {
    let own = root.join("mod/code/code.bin");
    match which {
        Which::Game => game_version::retail_code_path(root),
        Which::Now if own.is_file() => own,
        Which::Theirs => root.join("build/merge/theirs.bin"),
        Which::Merged => root.join("build/merge/merged.bin"),
        _ => codebin::version_code_path(root),
    }
}

/// When a file was written, and its size: whether it is still the same one.
fn stamp(p: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

struct Open {
    path: PathBuf,
    stamp: Option<(SystemTime, u64)>,
    engine: Arc<Engine>,
}

/// Function starts and who calls them, for one program.
pub struct Calls {
    pub list: Vec<Call>,
    to: HashMap<u32, Vec<u32>>,
}

impl Calls {
    fn new(code: &[u8], funcs: &[Func]) -> Calls {
        let list = program::calls(code, funcs);
        let mut to: HashMap<u32, Vec<u32>> = HashMap::new();
        for (i, c) in list.iter().enumerate() {
            to.entry(c.to).or_default().push(i as u32);
        }
        Calls { list, to }
    }
    pub fn of(&self, at: u32) -> impl Iterator<Item = &Call> {
        self.to.get(&at).into_iter().flatten().map(|i| &self.list[*i as usize])
    }
    pub fn count(&self, at: u32) -> usize {
        self.to.get(&at).map_or(0, Vec::len)
    }
    /// What the function with this number calls, each once.
    pub fn from(&self, index: usize) -> Vec<u32> {
        let from = self.list.partition_point(|c| (c.from as usize) < index);
        let mut seen = HashSet::new();
        self.list[from..].iter().take_while(|c| c.from as usize == index).map(|c| c.to).filter(|a| seen.insert(*a)).collect()
    }
}

pub struct Project {
    root: PathBuf,
    start: fn() -> Command,
    pub names: Shared,
    open: Mutex<HashMap<Which, Open>>,
}

impl Project {
    pub fn new(root: &Path, names: Shared, start: fn() -> Command) -> Project {
        Project { root: root.to_path_buf(), start, names, open: Mutex::default() }
    }

    /// Whether there is a game to read.
    pub fn exists(&self) -> bool {
        code_path(&self.root, Which::Now).is_file()
    }

    /// The folder of what is written once and used by every project.
    pub fn folder(root: &Path) -> PathBuf {
        root.join("decomp/readable_c")
    }

    /// Whether this program's file was written since it was opened, or was never opened.
    pub fn is_old(&self, which: Which) -> bool {
        let path = code_path(&self.root, which);
        self.open.lock().unwrap_or_else(|e| e.into_inner()).get(&which).is_none_or(|o| o.path != path || o.stamp != stamp(&path))
    }

    pub fn engine(&self, which: Which) -> Result<Arc<Engine>, String> {
        let path = code_path(&self.root, which);
        let now = stamp(&path);
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        // the same file is the same program, whatever it is asked for as
        if let Some(o) = open.values().find(|o| o.path == path && o.stamp == now) {
            let (engine, stamp) = (o.engine.clone(), o.stamp);
            open.insert(which, Open { path, stamp, engine: engine.clone() });
            return Ok(engine);
        }
        let code = Arc::new(std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?);
        let funcs = Arc::new(functions(&self.root, which, &code));
        let engine = Arc::new(Engine::open(&Self::folder(&self.root), path.clone(), code, funcs, self.start)?);
        open.insert(which, Open { path, stamp: now, engine: engine.clone() });
        Ok(engine)
    }

    /// The text the decompiler gives, without names.
    pub fn raw(&self, which: Which, at: u32) -> Text {
        match self.engine(which).map(|e| e.look(at)) {
            Ok(Look::Ready(t)) => Text::Ready(t),
            Ok(Look::Working(t)) => Text::Working(t),
            Ok(Look::Failed(e)) | Err(e) => Text::Failed(e),
        }
    }

    pub fn text(&self, which: Which, at: u32) -> Text {
        self.text_of(which, at, false)
    }

    /// `foreign`: the program has something else there than the game.
    fn text_of(&self, which: Which, at: u32, foreign: bool) -> Text {
        let raw = match self.raw(which, at) {
            Text::Ready(t) => t,
            other => return other,
        };
        let Some(names) = self.names.get() else { return Text::Working(Instant::now()) };
        // the names of the variables belong to the text of the untouched game
        let mut game = None;
        if which != Which::Game && !foreign && names.locals.get(&at).is_some_and(|l| l.text != text_hash(&raw)) {
            match self.raw(Which::Game, at) {
                Text::Ready(t) => game = Some(t),
                Text::Working(t) => return Text::Working(t),
                Text::Failed(_) => {}
            }
        }
        match self.engine(which) {
            Ok(e) => Text::Ready(readable::write(names, &Source { at, text: &raw, retail: game.as_deref(), code: e.code(), foreign }).into()),
            Err(e) => Text::Failed(e),
        }
    }

    /// Every function that has one of these addresses in it, one after the other. A mod can put several into the place
    /// of one.
    pub fn around(&self, which: Which, addresses: &[u32]) -> Result<String, String> {
        const MOST: usize = 12;
        let engine = self.engine(which)?;
        let funcs = engine.funcs();
        let game = self.engine(Which::Before)?;
        let inside = |list: &[Func], a: u32| list.partition_point(|f| f.address <= a).checked_sub(1).filter(|i| a < list[*i].address + list[*i].size);
        let of = |a: &u32| {
            // a jump into the middle of a function looks like a new one there; it still is the same function while
            // it begins as before. Otherwise a mod uses its space for something else
            let old = inside(game.funcs(), *a).map(|i| game.funcs()[i].address);
            let old = old.filter(|o| program::word(game.code(), *o) == program::word(engine.code(), *o));
            old.and_then(|o| funcs.binary_search_by_key(&o, |f| f.address).ok()).or_else(|| inside(funcs, *a))
        };
        let mut found: Vec<usize> = addresses.iter().filter_map(of).collect();
        found.sort_unstable();
        found.dedup();
        if found.is_empty() {
            return Err("there is no function here, only data".into());
        }
        let texts: Vec<String> = found.iter().take(MOST).map(|i| {
            let at = funcs[*i].address;
            let old = inside(game.funcs(), at).map(|i| &game.funcs()[i]);
            let foreign = old.is_none_or(|f| is_replaced(game.code(), engine.code(), f.address, f.size));
            self.wait_for(which, at, foreign).map_or_else(|e| format!("// {at:08X}: no C ({e})\n"), |t| t.trim_end().to_string() + "\n")
        }).collect();
        let more = if found.len() > MOST { format!("\n// and {} more functions\n", found.len() - MOST) } else { String::new() };
        Ok(texts.join("\n") + &more)
    }

    pub fn wait(&self, which: Which, at: u32) -> Result<Arc<str>, String> {
        self.wait_for(which, at, false)
    }

    fn wait_for(&self, which: Which, at: u32, foreign: bool) -> Result<Arc<str>, String> {
        self.names.wait();
        loop {
            match self.text_of(which, at, foreign) {
                Text::Ready(t) => return Ok(t),
                Text::Failed(e) => return Err(e),
                Text::Working(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
    }
}

pub fn calls(e: &Engine) -> Calls {
    Calls::new(e.code(), e.funcs())
}

/// The functions of a program: the project's list, what a translation added, and what a mod added.
fn functions(root: &Path, which: Which, code: &[u8]) -> Vec<Func> {
    let text = |f: &serde_json::Map<String, serde_json::Value>, k: &str| f.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let number = |f: &serde_json::Map<String, serde_json::Value>, k: &str| f.get(k).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let mut list: Vec<Func> = code_edit::catalogue(root)
        .iter()
        .filter(|f| !f.contains_key("place") && (which != Which::Game || text(f, "patch_kind") != "cave"))
        .map(|f| Func { address: number(f, "address"), size: number(f, "size"), thumb: text(f, "mode") == "thumb" })
        .filter(|f| f.address >= program::BASE && f.address < program::DATA_START)
        .collect();
    list.dedup_by_key(|f| f.address);
    // for the untouched game the list is complete already
    if which == Which::Game { list } else { program::complete(code, &list, program::DATA_START).0 }
}
