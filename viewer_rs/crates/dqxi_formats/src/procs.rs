//! Ending processes this program started, without helper programs (taskkill, PowerShell).

use std::path::Path;

/// (process id, parent id) of everything running
#[cfg(windows)]
fn running() -> Vec<(u32, u32)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let mut out = vec![];
    // SAFETY: the snapshot handle is checked and closed; the entry carries its own size
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut e);
        while more != 0 {
            out.push((e.th32ProcessID, e.th32ParentProcessID));
            more = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

/// Ends one process. False when it could not be ended (already gone, or not ours to end).
#[cfg(windows)]
pub fn kill(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    // SAFETY: the handle is checked and closed
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if h.is_null() {
            return false;
        }
        let ok = TerminateProcess(h, 1) != 0;
        CloseHandle(h);
        ok
    }
}

/// When a process started (100 ns ticks); a child never started before its parent, which tells a real child from an
/// unrelated process whose dead parent's id was handed out again.
#[cfg(windows)]
fn started(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: the handle is checked and closed; four valid out pointers
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut t: [FILETIME; 4] = std::mem::zeroed();
        let p = t.as_mut_ptr();
        let ok = GetProcessTimes(h, p, p.add(1), p.add(2), p.add(3));
        CloseHandle(h);
        (ok != 0).then(|| (t[0].dwHighDateTime as u64) << 32 | t[0].dwLowDateTime as u64)
    }
}

/// Ends a process and everything it started.
#[cfg(windows)]
pub fn kill_tree(pid: u32) {
    let all = running();
    let mut tree = vec![pid];
    let mut i = 0;
    while i < tree.len() {
        let parent = tree[i];
        let since = started(parent);
        for &(p, pp) in &all {
            if pp == parent && p != 0 && !tree.contains(&p) && started(p) >= since {
                tree.push(p);
            }
        }
        i += 1;
    }
    for p in tree {
        kill(p);
    }
}

/// Ends every process running exactly this program file; the same program elsewhere is left alone.
#[cfg(windows)]
pub fn kill_by_path(exe: &Path) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    let want = std::path::absolute(exe).unwrap_or_else(|_| exe.to_path_buf()).to_string_lossy().to_lowercase();
    for (pid, _) in running() {
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        // SAFETY: the handle is checked and closed; n is the buffer's length
        let ok = unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                continue;
            }
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n);
            CloseHandle(h);
            ok
        };
        if ok != 0 && String::from_utf16_lossy(&buf[..n as usize]).to_lowercase() == want {
            kill(pid);
        }
    }
}

#[cfg(not(windows))]
pub fn kill(pid: u32) -> bool {
    std::process::Command::new("kill").arg(pid.to_string()).status().is_ok_and(|s| s.success())
}
#[cfg(not(windows))]
pub fn kill_tree(pid: u32) {
    kill(pid);
}
#[cfg(not(windows))]
pub fn kill_by_path(exe: &Path) {
    let _ = std::process::Command::new("pkill").arg("-f").arg(exe).status();
}

#[cfg(all(test, windows))]
mod tests {
    /// cmd starts ping: ending cmd's tree ends both
    #[test]
    fn ends_the_whole_tree() {
        let mut c = std::process::Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1 >nul"]).spawn().unwrap();
        // a busy PC needs a moment to start it
        let mut kids: Vec<u32> = vec![];
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            kids = super::running().iter().filter(|p| p.1 == c.id()).map(|p| p.0).collect();
            if !kids.is_empty() {
                break;
            }
        }
        assert!(!kids.is_empty());
        super::kill_tree(c.id());
        c.wait().unwrap();
        // and one to end it; on its own the ping runs far longer
        let gone = (0..50).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            !super::running().iter().any(|p| kids.contains(&p.0))
        });
        assert!(gone);
    }
}
