//! Decompiles on demand in the background, what is asked for first; and everything at once when asked to.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::program::{self, Func};
use crate::store::{Entry, Store};
use crate::worker::{Failed, Job, Worker};

/// Goes up when the core or the way it is used changes: older texts are not used any more.
const VERSION: u64 = 1;
/// A function that takes longer is left out when everything is prepared. A click waits until it is stopped.
const LONGEST: Duration = Duration::from_secs(60);
const LONGEST_CLICK: Duration = Duration::from_secs(15 * 60);
/// A decompiler nobody uses gives its memory back.
const IDLE: Duration = Duration::from_secs(90);
/// Texts kept in memory.
const KEEP: usize = 600;

/// Measured with the whole game: milliseconds of one processor for each byte of machine code, and bytes of the file
/// for each of them. The first one is replaced by what this computer needed, once there is enough of it.
const MS_PER_BYTE: f64 = 0.1;
const FILE_PER_BYTE: f64 = 2.5;
/// What one decompiler takes in memory.
pub const MEMORY_EACH: u64 = 200 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Look {
    /// the decompiler's own text
    Ready(Arc<str>),
    /// since when
    Working(Instant),
    Failed(String),
}

#[derive(Default)]
struct Queue {
    first: VecDeque<u32>,
    later: VecDeque<u32>,
    working: HashMap<u32, Instant>,
    done: HashMap<u32, Look>,
    /// the oldest text first
    order: VecDeque<u32>,
    stop: HashSet<u32>,
    threads: bool,
}

/// How far "prepare everything" is.
#[derive(Default)]
pub struct All {
    pub total: AtomicUsize,
    pub done: AtomicUsize,
    /// left out: too slow or broken
    pub failed: AtomicUsize,
    /// bytes of machine code: a better measure for the time than the number of functions
    bytes: AtomicU64,
    bytes_done: AtomicU64,
    stop: AtomicBool,
    running: AtomicU32,
    since: Mutex<Option<Instant>>,
    error: Mutex<String>,
}

impl All {
    pub fn running(&self) -> bool {
        self.running.load(Relaxed) > 0
    }
    pub fn stopping(&self) -> bool {
        self.running() && self.stop.load(Relaxed)
    }
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
    pub fn error(&self) -> String {
        lock(&self.error).clone()
    }
    pub fn part(&self) -> f32 {
        self.bytes_done.load(Relaxed) as f32 / self.bytes.load(Relaxed).max(1) as f32
    }
    /// How long it will still take, once that can be said.
    pub fn left(&self) -> Option<Duration> {
        let (part, t) = (self.part(), (*lock(&self.since))?.elapsed());
        (part > 0.02 && t.as_secs() >= 3).then(|| t.mul_f32((1.0 - part).max(0.0) / part))
    }
}

struct Shared {
    job: Job,
    code: Arc<Vec<u8>>,
    keys: Vec<i64>,
    at: HashMap<u32, usize>,
    store: Store,
    have: Mutex<HashSet<u32>>,
    queue: Mutex<Queue>,
    wake: Condvar,
    closed: AtomicBool,
    all: All,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One program (`code.bin` as the game has it, or as a mod has it) and what was decompiled of it.
pub struct Engine(Arc<Shared>);

/// What preparing everything takes on this computer.
#[derive(Clone, Copy, Debug)]
pub struct Estimate {
    pub functions: usize,
    pub time: Duration,
    pub bytes: u64,
    pub at_once: usize,
    /// the time comes from what this computer has done already
    pub measured: bool,
}

/// How many decompilers work at once: two processors stay free, and there is memory for all of them.
pub fn at_once(memory: Option<u64>) -> usize {
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    let fit = memory.map_or(usize::MAX, |m| (m / 2 / MEMORY_EACH) as usize);
    cores.saturating_sub(2).min(fit).clamp(1, 12)
}

/// What preparing everything takes when nothing is known about the computer yet (before there is a project).
pub fn typical(memory: Option<u64>) -> Estimate {
    let (bytes, at_once) = ((crate::program::TEXT_END - crate::program::BASE) as f64, at_once(memory));
    let time = Duration::from_secs_f64(MS_PER_BYTE * bytes / 1000.0 / at_once as f64 + 2.0);
    Estimate { functions: 23_756, time, bytes: (bytes * FILE_PER_BYTE) as u64, at_once, measured: false }
}

impl Engine {
    /// `dir`: the folder for the file with the texts. `code`: `file` as it was read.
    pub fn open(dir: &Path, file: PathBuf, code: Arc<Vec<u8>>, funcs: Arc<Vec<Func>>, start: fn() -> Command) -> Result<Engine, String> {
        let store = Store::open(&dir.join("functions.db"))?;
        let version = VERSION;
        let keys: Vec<i64> = {
            use rayon::prelude::*;
            (0..funcs.len()).into_par_iter().map(|i| program::key(&code, &funcs, i, version)).collect()
        };
        let have = store.keys();
        let have = funcs.iter().zip(&keys).filter(|(f, k)| have.contains(&(f.address, **k))).map(|(f, _)| f.address).collect();
        let at = funcs.iter().enumerate().map(|(i, f)| (f.address, i)).collect();
        let job = Job { start, spec: dir.join("processor"), code: file, funcs };
        Ok(Engine(Arc::new(Shared { job, code, keys, at, store, have: Mutex::new(have), queue: Default::default(), wake: Condvar::new(), closed: AtomicBool::new(false), all: All::default() })))
    }

    pub fn funcs(&self) -> &Arc<Vec<Func>> {
        &self.0.job.funcs
    }

    pub fn code(&self) -> &Arc<Vec<u8>> {
        &self.0.code
    }

    /// The text of the function that starts at `at`; asks for it when it is not there yet.
    pub fn look(&self, at: u32) -> Look {
        let s = &self.0;
        let mut q = lock(&s.queue);
        if let Some(l) = q.done.get(&at) {
            return l.clone();
        }
        if let Some(t) = q.working.get(&at) {
            return Look::Working(*t);
        }
        let Some(i) = s.at.get(&at) else { return Look::Failed("no function starts here".into()) };
        // from the file at once: that takes less than a frame
        if lock(&s.have).contains(&at) && let Some((_, text)) = s.store.get(at, s.keys[*i]) {
            let l = Look::Ready(text.into());
            keep(&mut q, at, l.clone());
            return l;
        }
        if !q.first.contains(&at) {
            q.first.push_front(at);
            q.first.truncate(8);
            q.later.retain(|a| *a != at);
            self.threads(&mut q);
            s.wake.notify_all();
        }
        Look::Working(Instant::now())
    }

    /// The text of a function, waiting for it.
    pub fn wait(&self, at: u32) -> Result<Arc<str>, String> {
        loop {
            match self.look(at) {
                Look::Ready(t) => return Ok(t),
                Look::Failed(e) => return Err(e),
                Look::Working(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    /// The text, if it is there already; not kept in memory.
    pub fn stored(&self, at: u32) -> Option<String> {
        let s = &self.0;
        if !self.has(at) {
            return None;
        }
        Some(s.store.get(at, s.keys[*s.at.get(&at)?])?.1)
    }

    pub fn has(&self, at: u32) -> bool {
        lock(&self.0.have).contains(&at)
    }

    /// Functions the reader may open next.
    pub fn soon(&self, next: impl IntoIterator<Item = u32>) {
        let s = &self.0;
        let mut q = lock(&s.queue);
        q.later.clear();
        {
            let have = lock(&s.have);
            let new: Vec<u32> = next.into_iter().filter(|a| s.at.contains_key(a) && !have.contains(a) && !q.done.contains_key(a) && !q.working.contains_key(a) && !q.first.contains(a)).take(40).collect();
            q.later.extend(new);
        }
        if !q.later.is_empty() {
            self.threads(&mut q);
            s.wake.notify_all();
        }
    }

    pub fn stop(&self, at: u32) {
        let mut q = lock(&self.0.queue);
        q.first.retain(|a| *a != at);
        if q.working.contains_key(&at) {
            q.stop.insert(at);
        } else {
            q.done.insert(at, Look::Failed("stopped".into()));
        }
    }

    pub fn again(&self, at: u32) {
        lock(&self.0.queue).done.remove(&at);
    }

    fn threads(&self, q: &mut Queue) {
        if std::mem::replace(&mut q.threads, true) {
            return;
        }
        // the second one also does what may be needed later, so a click never waits behind that
        for later in [false, true] {
            let s = self.0.clone();
            std::thread::spawn(move || s.work(later));
        }
    }

    pub fn store(&self) -> &Store {
        &self.0.store
    }

    pub fn all(&self) -> &All {
        &self.0.all
    }

    /// Functions whose text is there, and how many there are.
    pub fn prepared(&self) -> (usize, usize) {
        (lock(&self.0.have).len(), self.0.keys.len())
    }

    pub fn is_whole(&self) -> bool {
        let (a, b) = self.prepared();
        a + self.0.all.failed.load(Relaxed) >= b
    }

    pub fn estimate(&self, memory: Option<u64>) -> Estimate {
        let s = &self.0;
        let left: u64 = {
            let have = lock(&s.have);
            s.job.funcs.iter().filter(|f| !have.contains(&f.address)).map(|f| f.size as u64).sum()
        };
        let (n, ms, bytes) = s.store.speed(|a| s.at.get(&a).map_or(0, |i| s.job.funcs[*i].size));
        let measured = n >= 60 && ms > 1000;
        let rate = if measured { ms as f64 / bytes.max(1) as f64 } else { MS_PER_BYTE };
        let at_once = at_once(memory);
        let (have, all) = self.prepared();
        let time = Duration::from_secs_f64(rate * left as f64 / 1000.0 / at_once as f64 + 2.0);
        Estimate { functions: all - have, time, bytes: (left as f64 * FILE_PER_BYTE) as u64, at_once, measured }
    }

    /// Decompiles everything that is still missing, in the background.
    pub fn prepare(&self, at_once: usize) {
        let s = &self.0;
        if s.all.running() {
            return;
        }
        let mut left: Vec<Func> = {
            let have = lock(&s.have);
            s.job.funcs.iter().filter(|f| !have.contains(&f.address)).copied().collect()
        };
        // the longest ones first, so that none is left over for the end; the others mixed, for a steady progress
        left.sort_by_key(|f| if f.size > 6000 { (0, u32::MAX - f.size) } else { (1, f.address.wrapping_mul(0x9e37_79b1)) });
        let a = &s.all;
        a.total.store(left.len(), Relaxed);
        a.bytes.store(left.iter().map(|f| f.size as u64 + 40).sum(), Relaxed);
        for n in [&a.done, &a.failed] {
            n.store(0, Relaxed);
        }
        a.bytes_done.store(0, Relaxed);
        a.stop.store(false, Relaxed);
        lock(&a.error).clear();
        *lock(&a.since) = Some(Instant::now());
        let (left, next) = (Arc::new(left), Arc::new(AtomicUsize::new(0)));
        a.running.store(at_once as u32, Relaxed);
        for _ in 0..at_once {
            let (s, left, next) = (s.clone(), left.clone(), next.clone());
            std::thread::spawn(move || {
                if let Err(e) = s.prepare(&left, &next) {
                    *lock(&s.all.error) = e;
                    s.all.stop();
                }
                s.all.running.fetch_sub(1, Relaxed);
            });
        }
    }

    pub fn clear(&self) -> Result<(), String> {
        self.0.store.clear()?;
        lock(&self.0.have).clear();
        Ok(())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.0.closed.store(true, Relaxed);
        self.0.all.stop();
        self.0.wake.notify_all();
    }
}

fn keep(q: &mut Queue, at: u32, l: Look) {
    if q.done.insert(at, l).is_none() {
        q.order.push_back(at);
    }
    while q.order.len() > KEEP {
        if let Some(old) = q.order.pop_front() {
            q.done.remove(&old);
        }
    }
}

impl Shared {
    fn worker(&self) -> Result<Worker, String> {
        let w = Worker::start(&self.job)?;
        // the texts are kept under the bytes this began with
        if std::fs::read(&self.job.code).is_ok_and(|now| now == **self.code) { Ok(w) } else { Err("the code was changed in the meantime".into()) }
    }

    fn work(&self, later: bool) {
        let mut worker: Option<Worker> = None;
        loop {
            let at = {
                let mut q = lock(&self.queue);
                loop {
                    if self.closed.load(Relaxed) {
                        return;
                    }
                    let next = q.first.pop_front().or_else(|| if later { q.later.pop_front() } else { None });
                    if let Some(at) = next {
                        q.working.insert(at, Instant::now());
                        break at;
                    }
                    let (g, t) = self.wake.wait_timeout(q, IDLE).unwrap_or_else(|e| e.into_inner());
                    q = g;
                    if t.timed_out() {
                        worker = None;
                    }
                }
            };
            let got = match worker.take().map_or_else(|| self.worker(), Ok) {
                Err(e) => Look::Failed(e),
                Ok(mut w) => {
                    let stop = || self.closed.load(Relaxed) || lock(&self.queue).stop.contains(&at);
                    match w.run(at, LONGEST_CLICK, &stop) {
                        Ok((ms, text)) => {
                            worker = Some(w);
                            // a full disk only means that the text has to be made again
                            if self.store.put(&[self.entry(at, ms, &text)]).is_ok() {
                                lock(&self.have).insert(at);
                            }
                            Look::Ready(text.into())
                        }
                        Err(Failed::Stopped) => Look::Failed("stopped".into()),
                        Err(Failed::TooLong) => Look::Failed("it took too long".into()),
                        Err(Failed::Other(e)) => Look::Failed(e),
                    }
                }
            };
            let mut q = lock(&self.queue);
            q.working.remove(&at);
            q.stop.remove(&at);
            keep(&mut q, at, got);
        }
    }

    fn entry(&self, at: u32, ms: u32, text: &str) -> Entry {
        Entry { address: at, key: self.keys[self.at[&at]], ms, text: text.to_string() }
    }

    fn prepare(&self, left: &[Func], next: &AtomicUsize) -> Result<(), String> {
        let mut worker = self.worker()?;
        let mut batch: Vec<Entry> = Vec::new();
        let save = |batch: &mut Vec<Entry>| -> Result<(), String> {
            self.store.put(batch)?;
            lock(&self.have).extend(batch.drain(..).map(|e| e.address));
            Ok(())
        };
        let stop = || self.all.stop.load(Relaxed);
        while let Some(f) = left.get(next.fetch_add(1, Relaxed)) {
            if stop() {
                break;
            }
            match worker.run(f.address, LONGEST, &stop) {
                Ok((ms, text)) => batch.push(self.entry(f.address, ms, &text)),
                Err(Failed::Stopped) => break,
                Err(_) => {
                    self.all.failed.fetch_add(1, Relaxed);
                    worker = self.worker()?;
                }
            }
            self.all.done.fetch_add(1, Relaxed);
            self.all.bytes_done.fetch_add(f.size as u64 + 40, Relaxed);
            if batch.len() >= 64 {
                save(&mut batch)?;
            }
        }
        save(&mut batch)
    }
}
