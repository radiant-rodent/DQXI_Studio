//! Runs one editor tool command (`tools.<module> …`, in-process via dqxi_formats::tools) on a worker thread
//! (game version switch, assembly edits, level tools). The panel polls it each frame and reads stdout / stderr.

use std::path::Path;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

#[derive(Clone, Debug, Default)]
pub struct ToolResult {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl ToolResult {
    /// The most useful single line: the error when it failed, else the last stdout line.
    pub fn summary(&self) -> String {
        let pick = if self.ok { &self.stdout } else if self.stderr.trim().is_empty() { &self.stdout } else { &self.stderr };
        pick.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string()
    }
}

#[derive(Default)]
pub struct ToolJob {
    rx: Option<Receiver<ToolResult>>,
    /// what is running, for the status line
    pub label: String,
    pub last: Option<ToolResult>,
}

impl ToolJob {
    pub fn running(&self) -> bool {
        self.rx.is_some()
    }

    /// Runs `tools.<module> <args>` (dqxi_formats::tools, in-process) on a thread, with `stdin` when given.
    pub fn start(&mut self, root: &Path, label: &str, module: &str, args: Vec<String>, stdin: Option<String>) {
        if self.running() {
            return;
        }
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.label = label.to_string();
        self.last = None;
        let root = root.to_path_buf();
        let module = module.to_string();
        std::thread::spawn(move || {
            let result = if dqxi_formats::tools::handles(&module) {
                let o = dqxi_formats::tools::run(&root, &module, &args, stdin.as_deref());
                ToolResult { ok: o.code == 0, stdout: o.stdout, stderr: o.stderr }
            } else {
                ToolResult { ok: false, stdout: String::new(), stderr: format!("{module} is not one of the editor's built-in tools") }
            };
            let _ = tx.send(result);
        });
    }

    /// Returns the result once, in the frame it arrives.
    pub fn poll(&mut self) -> Option<ToolResult> {
        let rx = self.rx.as_ref()?;
        match rx.try_recv() {
            Ok(result) => {
                self.rx = None;
                self.last = Some(result.clone());
                Some(result)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                let result = ToolResult { ok: false, stdout: String::new(), stderr: "the tool stopped".into() };
                self.last = Some(result.clone());
                Some(result)
            }
        }
    }
}
