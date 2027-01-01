//! Copy, cut and paste through the clipboard of Windows. eframe is built without its clipboard feature (`arboard`), so
//! without this a copied text never leaves the app and nothing can be pasted into it.

use eframe::egui;

/// The keys come as plain key presses (`NativeOptions::clipboard_shortcuts` is off) and become clipboard events here.
pub struct Clipboard {
    read: fn() -> Option<String>,
    write: fn(&str) -> bool,
}

/// Does the app look after the clipboard itself?
pub const OWN: bool = cfg!(windows);

pub fn install(ctx: &egui::Context) {
    #[cfg(windows)]
    ctx.add_plugin(Clipboard { read: system::read, write: system::write });
    #[cfg(not(windows))]
    let _ = ctx;
}

impl egui::Plugin for Clipboard {
    fn debug_name(&self) -> &'static str {
        "clipboard"
    }

    fn input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        let mut events = Vec::with_capacity(input.events.len());
        for event in input.events.drain(..) {
            let egui::Event::Key { key, pressed: true, modifiers: m, .. } = event else {
                events.push(event);
                continue;
            };
            use egui::Key;
            if key == Key::Copy || (m.command_only() && key == Key::C) || (m.ctrl && key == Key::Insert) {
                // the key as well: the 2D editor copies tiles with it
                events.extend([event, egui::Event::Copy]);
            } else if key == Key::Cut || (m.command_only() && key == Key::X) || (m.shift && key == Key::Delete) {
                events.push(egui::Event::Cut);
            } else if key == Key::Paste || (m.command_only() && key == Key::V) || (m.shift && key == Key::Insert) {
                if let Some(text) = (self.read)().filter(|t| !t.is_empty()) {
                    events.push(egui::Event::Paste(text.replace("\r\n", "\n")));
                }
            } else {
                events.push(event);
            }
        }
        input.events = events;
    }

    fn output_hook(&mut self, _: &egui::Context, output: &mut egui::FullOutput) {
        for command in &output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command
                && !(self.write)(&text.replace("\r\n", "\n").replace('\n', "\r\n"))
            {
                eprintln!("the text could not be copied: another program is using the clipboard");
            }
        }
    }
}

#[cfg(windows)]
mod system {
    use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

    /// The clipboard while it is open.
    struct Open;

    impl Open {
        fn new() -> Option<Open> {
            // another program may have it for a moment
            for _ in 0..20 {
                // SAFETY: a plain call; closed when `Open` is dropped
                if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                    return Some(Open);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            None
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: this thread opened it
            unsafe { CloseClipboard() };
        }
    }

    pub fn read() -> Option<String> {
        let _open = Open::new()?;
        // SAFETY: the block belongs to the clipboard, which stays open; it is read only within its size
        unsafe {
            let block: HGLOBAL = GetClipboardData(CF_UNICODETEXT as u32);
            if block.is_null() {
                return None;
            }
            let at = GlobalLock(block) as *const u16;
            if at.is_null() {
                return None;
            }
            let all = std::slice::from_raw_parts(at, GlobalSize(block) / 2);
            let text = String::from_utf16_lossy(all.split(|c| *c == 0).next().unwrap_or_default());
            GlobalUnlock(block);
            Some(text)
        }
    }

    pub fn write(text: &str) -> bool {
        let text: Vec<u16> = text.encode_utf16().filter(|c| *c != 0).chain([0]).collect();
        let Some(_open) = Open::new() else { return false };
        // SAFETY: the block has room for the whole text; once it is set it belongs to Windows
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2);
            if block.is_null() {
                return false;
            }
            let at = GlobalLock(block) as *mut u16;
            if at.is_null() {
                GlobalFree(block);
                return false;
            }
            std::ptr::copy_nonoverlapping(text.as_ptr(), at, text.len());
            GlobalUnlock(block);
            EmptyClipboard();
            if SetClipboardData(CF_UNICODETEXT as u32, block).is_null() {
                GlobalFree(block);
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static HELD: Mutex<String> = Mutex::new(String::new());

    #[test]
    fn keys_copy_cut_and_paste() {
        let ctx = egui::Context::default();
        ctx.add_plugin(Clipboard {
            read: || Some(HELD.lock().unwrap().clone()),
            write: |t| {
                *HELD.lock().unwrap() = t.to_string();
                true
            },
        });
        let mut text = "one\ntwo".to_string();
        let mut press = |keys: &[(egui::Key, egui::Modifiers)]| {
            let events = keys.iter().map(|&(key, modifiers)| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }).collect();
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                ui.add(egui::TextEdit::multiline(&mut text)).request_focus();
            });
            out.textures_delta.clear();
            text.clone()
        };
        use egui::{Key, Modifiers as M};
        press(&[]);
        press(&[(Key::A, M::COMMAND), (Key::C, M::COMMAND)]);
        assert_eq!(*HELD.lock().unwrap(), "one\r\ntwo");
        assert_eq!(press(&[(Key::End, M::COMMAND), (Key::V, M::COMMAND)]), "one\ntwoone\ntwo");
        assert_eq!(press(&[(Key::A, M::COMMAND), (Key::X, M::COMMAND)]), "");
        assert_eq!(press(&[(Key::Insert, M::SHIFT)]), "one\ntwoone\ntwo");
        // with Alt Gr it is a character of some keyboards, not a shortcut
        assert_eq!(press(&[(Key::V, M::COMMAND | M::ALT)]), "one\ntwoone\ntwo");
    }
}
