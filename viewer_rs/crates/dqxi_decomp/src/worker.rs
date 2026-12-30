//! One decompiler in a process of its own. `main` is what that process runs.

use std::ffi::{CString, c_char, c_void};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crate::program::Func;

unsafe extern "C" {
    fn dec_open(spec: *const c_char, code: *const u8, size: u32, functions: *const u32, count: u32, error: *mut *mut c_char, error_size: *mut u32) -> *mut c_void;
    fn dec_run(program: *mut c_void, at: u32, size: *mut u32) -> *mut c_char;
    fn dec_free(text: *mut c_char);
}

/// The first line of a worker that is ready; whatever comes before it is not for us.
const READY: &str = "@@decompiler ready";
const SPEC: [(&str, &[u8]); 4] = [
    ("ARM.ldefs", include_bytes!("../ghidra/spec/ARM.ldefs")),
    ("ARM6_le.sla", include_bytes!("../ghidra/spec/ARM6_le.sla")),
    ("ARM_v45.cspec", include_bytes!("../ghidra/spec/ARM_v45.cspec")),
    ("ARMt_v6.pspec", include_bytes!("../ghidra/spec/ARMt_v6.pspec")),
];

/// Writes the description of the processor, which the core reads from files. Several workers start at once and may
/// read them already, so a file is never there in part.
pub fn write_spec(dir: &Path) -> Result<(), String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for (name, data) in SPEC {
        let p = dir.join(name);
        if std::fs::read(&p).is_ok_and(|old| old == data) {
            continue;
        }
        let new = dir.join(format!("{name}.{}.new", std::process::id()));
        let made = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&new, data)).and_then(|()| std::fs::rename(&new, &p));
        if let Err(e) = made {
            _ = std::fs::remove_file(&new);
            // another Studio may have written it meanwhile
            if !std::fs::read(&p).is_ok_and(|now| now == data) {
                return Err(format!("{}: {e}", p.display()));
            }
        }
    }
    Ok(())
}

/// Takes the text the core allocated.
///
/// # Safety
/// `p` comes from the core and has `n` bytes.
unsafe fn take(p: *mut c_char, n: u32) -> Vec<u8> {
    unsafe {
        let v = std::slice::from_raw_parts(p as *const u8, n as usize).to_vec();
        dec_free(p);
        v
    }
}

/// The program of the worker's process: reads what to work on, then addresses, until its input ends.
pub fn main() -> i32 {
    // deep expressions need more stack than the main thread has
    let work = || match serve() {
        Ok(()) => 0,
        Err(e) => {
            println!("@@error {}", e.replace(['\r', '\n'], " "));
            1
        }
    };
    std::thread::Builder::new().stack_size(256 << 20).spawn(work).map(|t| t.join().unwrap_or(1)).unwrap_or(1)
}

fn serve() -> Result<(), String> {
    // reading on its own thread: when Studio is gone, this ends at once and not after the function it is busy with
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for l in std::io::stdin().lock().lines().map_while(Result::ok) {
            _ = tx.send(l);
        }
        std::process::exit(0);
    });
    let line = || rx.recv().ok();
    let missing = || "the decompiler was started without its input".to_string();
    let (spec, file, count) = (line().ok_or_else(missing)?, line().ok_or_else(missing)?, line().ok_or_else(missing)?);
    let code = std::fs::read(&file).map_err(|e| format!("{file}: {e}"))?;
    let count: usize = count.parse().map_err(|_| missing())?;
    let mut list = Vec::with_capacity(count * 3);
    for _ in 0..count {
        let l = line().ok_or_else(missing)?;
        list.extend(l.split(' ').filter_map(|n| u32::from_str_radix(n, 16).ok()));
    }
    if list.len() != count * 3 {
        return Err(missing());
    }
    // the core opens files by names in the code page of Windows, which cannot say every folder: so it looks where it is
    std::env::set_current_dir(&spec).map_err(|e| format!("{spec}: {e}"))?;
    let dir = CString::new(".").map_err(|e| e.to_string())?;
    let (mut error, mut n) = (std::ptr::null_mut(), 0);
    // SAFETY: the pointers and lengths belong to live values; `code` lives as long as the program
    let program = unsafe { dec_open(dir.as_ptr(), code.as_ptr(), code.len() as u32, list.as_ptr(), count as u32, &mut error, &mut n) };
    if program.is_null() {
        // SAFETY: the core sets `error` when it returns nothing
        return Err(String::from_utf8_lossy(&unsafe { take(error, n) }).into_owned());
    }
    let mut out = std::io::stdout();
    let bad = |e: std::io::Error| e.to_string();
    writeln!(out, "\n{READY}").and_then(|()| out.flush()).map_err(bad)?;
    while let Some(l) = line() {
        let Ok(at) = u32::from_str_radix(l.trim(), 16) else { continue };
        let since = Instant::now();
        let mut n = 0;
        // SAFETY: `program` is open; the core returns a text of `n` bytes
        let text = unsafe { take(dec_run(program, at, &mut n), n) };
        writeln!(out, "@@{} {}", since.elapsed().as_millis(), text.len()).and_then(|()| out.write_all(&text)).and_then(|()| out.flush()).map_err(bad)?;
    }
    Ok(())
}

/// What a worker works on, and how its process is started.
#[derive(Clone)]
pub struct Job {
    /// starts a program that calls `main`
    pub start: fn() -> Command,
    /// folder for the description of the processor
    pub spec: PathBuf,
    pub code: PathBuf,
    pub funcs: std::sync::Arc<Vec<Func>>,
}

pub struct Worker {
    child: Child,
    input: ChildStdin,
    /// time and text
    texts: Receiver<Result<(u32, String), String>>,
}

#[derive(Debug, PartialEq)]
pub enum Failed {
    /// the caller wanted it to stop
    Stopped,
    TooLong,
    Other(String),
}

impl Worker {
    pub fn start(job: &Job) -> Result<Worker, String> {
        write_spec(&job.spec)?;
        let mut c = (job.start)();
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000 | 0x4000); // no window, below normal priority
        let mut child = c.spawn().map_err(|e| format!("the decompiler does not start: {e}"))?;
        let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else { return Err("the decompiler has no input".into()) };
        let (tx, texts) = channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(output);
            let mut l = String::new();
            loop {
                l.clear();
                if r.read_line(&mut l).unwrap_or(0) == 0 {
                    return;
                }
                if let Some(e) = l.strip_prefix("@@error ") {
                    _ = tx.send(Err(e.trim().to_string()));
                    return;
                }
                if l.trim() == READY {
                    _ = tx.send(Ok((0, String::new())));
                    continue;
                }
                let Some((ms, n)) = l.strip_prefix("@@").and_then(|l| l.trim().split_once(' ')).and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))) else { continue };
                let mut text = vec![0; n];
                if r.read_exact(&mut text).is_err() || tx.send(Ok((ms, String::from_utf8_lossy(&text).into_owned()))).is_err() {
                    return;
                }
            }
        });
        let mut all = format!("{}\n{}\n{}\n", job.spec.display(), job.code.display(), job.funcs.len());
        job.funcs.iter().for_each(|f| all += &format!("{:x} {:x} {:x}\n", f.address, f.size, f.thumb as u32));
        let sent = input.write_all(all.as_bytes()).and_then(|()| input.flush());
        let w = Worker { child, input, texts };
        match w.texts.recv_timeout(Duration::from_secs(60)) {
            Ok(Ok(_)) => Ok(w),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(sent.err().map_or("the decompiler does not start".into(), |e| format!("the decompiler does not start: {e}"))),
        }
    }

    /// The C of one function and the milliseconds it took. After a failure the worker is of no use any more.
    pub fn run(&mut self, at: u32, longest: Duration, stop: &dyn Fn() -> bool) -> Result<(u32, String), Failed> {
        writeln!(self.input, "{at:x}").and_then(|()| self.input.flush()).map_err(|e| Failed::Other(e.to_string()))?;
        let since = Instant::now();
        loop {
            match self.texts.recv_timeout(Duration::from_millis(20)) {
                Ok(Ok(t)) => return Ok(t),
                Ok(Err(e)) => return Err(Failed::Other(e)),
                Err(RecvTimeoutError::Disconnected) => return Err(Failed::Other("the decompiler ended with an error".into())),
                Err(RecvTimeoutError::Timeout) if stop() => return Err(Failed::Stopped),
                Err(RecvTimeoutError::Timeout) if since.elapsed() > longest => return Err(Failed::TooLong),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        _ = self.child.kill();
        _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processor_files_are_never_there_in_part() {
        let dir = std::env::temp_dir().join(format!("dqxi_spec_{}", std::process::id()));
        std::thread::scope(|s| {
            for _ in 0..12 {
                s.spawn(|| {
                    write_spec(&dir).unwrap();
                    assert!(SPEC.iter().all(|(n, d)| std::fs::read(dir.join(n)).unwrap() == *d));
                });
            }
        });
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), SPEC.len(), "nothing else is left");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
