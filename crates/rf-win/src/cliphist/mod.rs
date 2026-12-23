//! The Windows side of our own clipboard history (Win+V): listening for changes, reading one change, pasting an entry, and finding
//! the caret to place the panel by. What is kept and what is dropped is decided in `rf_core::cliphist` (pure, tested there).
//!
//! No function here logs the content of the clipboard: a test scans the sources for it.

pub mod caret;
pub mod listener;
pub mod paste;
pub mod read;

/// Makes the window one that a click does not bring to the front (`WS_EX_NOACTIVATE`), so that the panel can be clicked while the
/// program the entry is pasted into keeps the keyboard. Whether this is enough for a toolkit window is to be seen on a screen.
pub fn make_no_activate(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE};
    unsafe {
        let h = HWND(hwnd as *mut _);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
    }
}

#[cfg(test)]
mod scans {
    /// The code of a source before its tests, comment lines removed.
    fn code_of(text: &str) -> String {
        text.split("#[cfg(test)]").next().unwrap_or(text).lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn no_log_statement_names_clipboard_content() {
        let banned = ["text", "kept", "Kept", "paths", "png", "dib", "content", "entry", "bytes", "units"];
        for (name, src) in [
            ("listener.rs", include_str!("listener.rs")),
            ("read.rs", include_str!("read.rs")),
            ("paste.rs", include_str!("paste.rs")),
            ("caret.rs", include_str!("caret.rs")),
        ] {
            let code = code_of(src);
            let mut rest = code.as_str();
            while let Some(at) = rest.find("log::") {
                let tail = &rest[at..];
                let end = tail.find(");").map_or(tail.len(), |e| e + 2);
                let stmt = &tail[..end];
                for b in banned {
                    // (format arguments only: the message text is plain words chosen here)
                    let args = stmt.split_once('"').and_then(|(_, r)| r.rsplit_once('"')).map_or("", |(_, a)| a);
                    assert!(!args.contains(b), "{name}: a log call formats `{b}`: {stmt}");
                    let inline: Vec<&str> = stmt.match_indices('{').map(|(i, _)| &stmt[i..]).collect();
                    for i in inline {
                        let name_end = i.find('}').unwrap_or(i.len());
                        assert!(!i[..name_end].contains(b), "{name}: a log call formats `{b}`: {stmt}");
                    }
                }
                rest = &tail[end.min(tail.len())..];
            }
        }
    }
}
