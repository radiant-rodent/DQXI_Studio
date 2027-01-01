//! The C of the engine's functions: made when a function is opened, or for all of them at once.

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use dqxi_decomp::engine::Engine;
use dqxi_decomp::project::{Calls, Project, Shared, Text, Which, calls};
use dqxi_decomp::readable::{self, Source};

use crate::data::code_usages::{Catalogue, Usage, Usages, scan_source};
use crate::utils::Dirs;

/// The decompiler is this program, started with another purpose.
pub fn start() -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap_or_else(|_| "DQXI-Studio.exe".into()));
    #[cfg(not(test))]
    c.arg("--decompiler");
    #[cfg(test)]
    c.args(["data::code_c::tests::the_decompiler", "--exact", "--ignored", "--nocapture"]);
    c
}

/// Every text there is, and where each name stands in them.
pub struct Whole {
    /// index of the function and its text
    pub texts: Vec<(usize, Box<str>)>,
    pub usages: Usages,
}

/// Reading all texts, in the background.
#[derive(Clone, Default)]
pub struct Reading {
    cell: Arc<OnceLock<Whole>>,
    begun: Arc<AtomicBool>,
    pub done: Arc<AtomicUsize>,
    pub total: Arc<AtomicUsize>,
}

impl Reading {
    pub fn get(&self) -> Option<&Whole> {
        self.cell.get()
    }
    pub fn busy(&self) -> bool {
        self.begun.load(Relaxed) && self.cell.get().is_none()
    }
}

pub struct CodeC {
    pub project: Arc<Project>,
    pub engine: Arc<Engine>,
    pub calls: Arc<Calls>,
    reading: Reading,
}

impl CodeC {
    /// `None` when there is no game yet, or its program cannot be read.
    pub fn open(dirs: &Dirs, names: Option<Shared>) -> Option<CodeC> {
        let names = names.unwrap_or_else(|| Shared::load(&dirs.root));
        let project = Project::new(&dirs.root, names, start);
        if !project.exists() {
            return None;
        }
        let engine = project.engine(Which::Now).map_err(|e| eprintln!("readable code: {e}")).ok()?;
        let calls = Arc::new(calls(&engine));
        Some(CodeC { project: Arc::new(project), engine, calls, reading: Reading::default() })
    }

    pub fn text(&self, at: u32, raw: bool) -> Text {
        if raw { self.project.raw(Which::Now, at) } else { self.project.text(Which::Now, at) }
    }

    /// The functions this one calls may be opened next.
    pub fn soon(&self, at: u32) {
        if let Ok(i) = self.engine.funcs().binary_search_by_key(&at, |f| f.address) {
            self.engine.soon(self.calls.from(i));
        }
    }

    pub fn reading(&self) -> &Reading {
        &self.reading
    }

    /// Reads all texts there are, unless that was done.
    pub fn read_all(&self, cat: &Arc<Catalogue>) {
        if self.reading.begun.swap(true, Relaxed) {
            return;
        }
        let (r, engine, project, cat) = (self.reading.clone(), self.engine.clone(), self.project.clone(), cat.clone());
        std::thread::spawn(move || {
            use rayon::prelude::*;
            let names = project.names.wait();
            let game = project.engine(Which::Game).ok();
            let has: Vec<(usize, u32)> = cat.by_addr.iter().enumerate().map(|(i, (a, _))| (i, *a)).filter(|(_, a)| engine.has(*a)).collect();
            r.total.store(has.len(), Relaxed);
            let one = |(i, at): &(usize, u32)| {
                let raw = engine.stored(*at)?;
                // a function that was changed takes the names of its variables from the untouched one
                let other = names.locals.get(at).is_some_and(|l| l.text != dqxi_decomp::names::text_hash(&raw));
                let retail = game.as_ref().filter(|_| other).and_then(|g| g.stored(*at));
                let text = readable::write(names, &Source { at: *at, text: &raw, retail: retail.as_deref(), code: engine.code(), foreign: false });
                let mut found = Usages::new();
                scan_source(&cat, *i, &cat.by_addr[*i].1, &text, &mut found);
                r.done.fetch_add(1, Relaxed);
                Some((*i, text.into_boxed_str(), found))
            };
            // leave something for the window
            let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).saturating_sub(2).max(1);
            let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(threads).build() else { return };
            let all: Vec<_> = pool.install(|| has.par_iter().filter_map(one).collect());
            let mut whole = Whole { texts: Vec::with_capacity(all.len()), usages: Usages::new() };
            for (i, text, found) in all {
                whole.texts.push((i, text));
                found.into_iter().for_each(|(name, mut list)| whole.usages.entry(name).or_default().append(&mut list));
            }
            _ = r.cell.set(whole);
        });
    }

    /// The texts have changed: read them again when they are needed.
    pub fn forget(&mut self) {
        self.reading = Reading::default();
    }

    /// Whether texts were made since they were read.
    pub fn is_behind(&self) -> bool {
        self.reading.get().is_some_and(|w| w.texts.len() != self.engine.prepared().0)
    }

    pub fn has_everything(&self) -> bool {
        self.engine.is_whole()
    }
}

/// Lines that hold `query`, at most `most`, and in how many functions there are any. Case counts only when `query`
/// has capital letters.
pub fn search(whole: &Whole, query: &str, most: usize) -> (Vec<Usage>, usize) {
    use rayon::prelude::*;
    let exact = query.chars().any(char::is_uppercase);
    let small = query.to_lowercase();
    let has = |s: &str| if exact { s.contains(query) } else { s.to_lowercase().contains(&small) };
    let found: Vec<Vec<Usage>> = whole
        .texts
        .par_iter()
        .filter(|(_, t)| has(t))
        .map(|(i, t)| {
            t.lines().enumerate().filter(|(_, l)| has(l)).map(|(n, l)| Usage { caller: *i, line: n as u32 + 1, snippet: l.trim().chars().take(140).collect(), call: false }).collect()
        })
        .collect();
    let functions = found.iter().filter(|l| !l.is_empty()).count();
    (found.into_iter().flatten().take(most).collect(), functions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::code::CodeIndex;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    const PRESENT: u32 = 0x0010_4DC0;

    /// A project with only the program and the names. `None` where there is no game.
    fn small_project(name: &str) -> Option<PathBuf> {
        let from = Dirs::detect().root;
        let code = std::fs::read(from.join("original/exefs/code.decompressed.bin")).ok()?;
        let to = std::env::temp_dir().join(format!("dqxi_c_{name}_{}", std::process::id()));
        for d in ["original/exefs", "decomp/ghidra", "orchestration/types/merged", "mod/code"] {
            std::fs::create_dir_all(to.join(d)).unwrap();
        }
        std::fs::write(to.join("original/exefs/code.decompressed.bin"), code).unwrap();
        let types = ["fields", "functions", "globals", "c_locals"].map(|n| format!("orchestration/types/merged/{n}.json"));
        for f in types.iter().map(String::as_str).chain(["decomp/ghidra/functions_merged.jsonl"]) {
            std::fs::copy(from.join(f), to.join(f)).unwrap();
        }
        Some(to)
    }

    fn wait<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
        let t = Instant::now();
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(t.elapsed() < Duration::from_secs(60), "{what} took too long");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn open(root: &Path) -> (Dirs, CodeIndex) {
        let dirs = Dirs::at(root.to_path_buf());
        let mut code = CodeIndex::default();
        code.ensure(&dirs);
        (dirs, code)
    }

    #[test]
    fn a_function_is_made_when_it_is_opened_and_callers_are_known_before() {
        // a folder whose name is in no one code page: the core itself only knows those
        let Some(root) = small_project("\u{f6}ffnen \u{958b}\u{304f}") else { return };
        let (_, mut code) = open(&root);
        let c = code.c.as_ref().expect("the program can be read");
        let i = code.find_addr(PRESENT).unwrap();
        let name = code.functions[i].name.clone();
        assert!(!name.starts_with("func_") && code.has_c(i));
        assert_eq!(c.engine.prepared().0, 0);
        // who calls it, without any C
        wait("the calls", || code.usages.ready().then_some(()));
        assert_eq!(code.usages_of(&name).unwrap().len(), code.count_usages(&name).unwrap());
        assert!(code.usages_of(&name).unwrap().iter().all(|u| u.line == 0 && u.call));
        let text = wait("the C", || match c.text(PRESENT, false) {
            Text::Ready(t) => Some(t),
            Text::Failed(e) => panic!("{e}"),
            Text::Working(_) => None,
        });
        assert!(text.contains(&format!("{name}(")), "{text}");
        // a function the project's list does not have
        let found = code.find_addr(0x0011_6AE0).unwrap();
        assert_eq!((code.functions[found].address, code.functions[found].status.as_str()), (0x0011_6AE0, "found"));
        // a search looks through what is there
        code.read_all();
        let r = code.c.as_ref().unwrap().reading().clone();
        wait("reading", || r.get().map(|_| ()));
        let (lines, functions) = search(r.get().unwrap(), &name, 100);
        assert!(functions >= 1 && !lines.is_empty());
        assert_eq!(search(r.get().unwrap(), "no such text", 100).1, 0);
        code.c = None;
        _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_saved_mod_shows_its_own_c_and_what_is_different() {
        let Some(root) = small_project("mod") else { return };
        let (dirs, mut code) = open(&root);
        assert!(!code.renew(&dirs), "nothing was saved");
        // "return 7" instead of the function, and a new function behind the game's code that it does not have yet
        let mut bytes = std::fs::read(root.join("original/exefs/code.decompressed.bin")).unwrap();
        let at = (PRESENT - 0x10_0000) as usize;
        bytes[at..at + 8].copy_from_slice(&[0x07, 0x00, 0xA0, 0xE3, 0x1E, 0xFF, 0x2F, 0xE1]);
        std::fs::write(root.join("mod/code/code.bin"), &bytes).unwrap();
        assert!(code.renew(&dirs));
        let c = code.c.as_ref().unwrap();
        assert!(c.project.wait(Which::Now, PRESENT).unwrap().contains("return 7;"));
        let d = crate::ui::code_changes::in_c(&c.project, PRESENT, "f", false).unwrap();
        assert!(d.new >= 1 && d.gone >= 1);
        let list = dqxi_formats::mod_diff::program(&root).unwrap();
        assert_eq!(list.iter().map(|d| (d.place.unwrap().0, d.function)).collect::<Vec<_>>(), [(PRESENT, true)]);
        // the function calls a new one that stands in its own old space
        for (i, w) in [0xE52D_E004u32, 0xEB00_0000, 0xE49D_F004, 0xE3A0_0007, 0xE12F_FF1E].into_iter().enumerate() {
            bytes[at + i * 4..at + i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        std::fs::write(root.join("mod/code/code.bin"), &bytes).unwrap();
        let list = dqxi_formats::mod_diff::program(&root).unwrap();
        assert_eq!(list.iter().map(|d| (d.place.unwrap().0, d.added)).collect::<Vec<_>>(), [(PRESENT, false), (PRESENT + 12, true)]);
        assert_eq!((list[1].gone, list[1].instead_of.as_deref()), (0, Some(list[0].name.as_str())));
        code.c = None;
        _ = std::fs::remove_dir_all(&root);
    }

    /// Not a test: what the tests start as the decompiler's process.
    #[test]
    #[ignore = "started by other tests"]
    fn the_decompiler() {
        std::process::exit(dqxi_decomp::worker::main());
    }
}
