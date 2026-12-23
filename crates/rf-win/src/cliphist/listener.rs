//! The clipboard listener: a thread with a message-only window that Windows tells (`WM_CLIPBOARDUPDATE`) whenever the clipboard
//! changes. One read per burst of changes; our own paste is skipped. The thread never touches the interface: it hands each kept item
//! to a callback.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rf_core::cliphist::Kept;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, GetClipboardOwner, RemoveClipboardFormatListener};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    TranslateMessage, WM_CLIPBOARDUPDATE, WM_CLOSE, WM_DESTROY, WNDCLASSEXW,
};
use windows::core::w;

/// How long after our own write an update with an old sequence number still counts as ours.
const OWN_WINDOW_MS: u64 = 2_000;
/// A program that fills the clipboard in steps posts several updates: wait this long and read the newest.
const SETTLE_MS: u64 = 40;

/// What the paste tells the listener about its own writes (shared with the listener thread).
#[derive(Default)]
pub struct Own {
    /// A write of ours is going on right now.
    expecting: AtomicBool,
    /// The sequence number after our last write (0: none).
    seq: AtomicU32,
    /// Milliseconds on the listener's clock when that write ended (0: never).
    at_ms: AtomicU64,
}

/// Whether the update with sequence number `seq` is our own paste. Pure, so the rule is tested: during a write everything is ours;
/// after it, any update numbered at or before our last write's number within two seconds is.
pub fn is_own(expecting: bool, own_seq: u32, own_age_ms: Option<u64>, seq: u32) -> bool {
    if expecting {
        return true;
    }
    match own_age_ms {
        Some(age) if own_seq != 0 && age <= OWN_WINDOW_MS => (seq.wrapping_sub(own_seq) as i32) <= 0,
        _ => false,
    }
}

pub struct Listener {
    hwnd: isize,
    thread: parking_lot::Mutex<Option<std::thread::JoinHandle<()>>>,
    own: Arc<Own>,
    start: Instant,
}

struct State {
    on_item: Box<dyn Fn(Kept) + Send>,
    own: Arc<Own>,
    start: Instant,
    last_seen: u32,
}

thread_local! {
    static STATE: std::cell::RefCell<Option<State>> = const { std::cell::RefCell::new(None) };
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CLIPBOARDUPDATE => {
            on_update(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                let _ = RemoveClipboardFormatListener(hwnd);
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn on_update(hwnd: HWND) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(st) = s.as_mut() else { return };
        if crate::clipboard::sequence() == st.last_seen {
            return;
        }
        // one read per burst: let the program finish, then take the newest state
        std::thread::sleep(Duration::from_millis(SETTLE_MS));
        let seq = crate::clipboard::sequence();
        st.last_seen = seq;
        let age = {
            let at = st.own.at_ms.load(Ordering::Acquire);
            (at != 0).then(|| (st.start.elapsed().as_millis() as u64).saturating_sub(at))
        };
        let ours = is_own(st.own.expecting.load(Ordering::Acquire), st.own.seq.load(Ordering::Acquire), age, seq)
            || unsafe { GetClipboardOwner() }.is_ok_and(|o| o == hwnd);
        match super::read::snapshot(hwnd, ours) {
            Ok(super::read::Outcome::Item(kept)) => (st.on_item)(kept),
            Ok(super::read::Outcome::Skipped(why)) => log::debug!("clipboard history: a change was not recorded ({why:?})"),
            Ok(super::read::Outcome::Nothing) => {}
            // (the event is dropped, not retried later)
            Err(e) => log::info!("clipboard history: the clipboard could not be read: {e}"),
        }
    });
}

/// Starts the listener thread. `on_item` runs on that thread for each change worth keeping.
pub fn start(on_item: impl Fn(Kept) + Send + 'static) -> anyhow::Result<Listener> {
    let own = Arc::new(Own::default());
    let start = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel::<anyhow::Result<isize>>();
    let st = State { on_item: Box::new(on_item), own: own.clone(), start, last_seen: crate::clipboard::sequence() };
    let thread = std::thread::Builder::new().name("rf-cliplisten".into()).spawn(move || unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("RustyFilesClipListener");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        // (a second start finds the class registered already: that is fine)
        RegisterClassExW(&wc);
        let hwnd = match CreateWindowExW(Default::default(), class, w!(""), Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(hinst.into()), None) {
            Ok(h) => h,
            Err(e) => {
                let _ = tx.send(Err(anyhow::anyhow!("the listener window: {e}")));
                return;
            }
        };
        if let Err(e) = AddClipboardFormatListener(hwnd) {
            let _ = DestroyWindow(hwnd);
            let _ = tx.send(Err(anyhow::anyhow!("AddClipboardFormatListener: {e}")));
            return;
        }
        STATE.with(|s| *s.borrow_mut() = Some(st));
        let _ = tx.send(Ok(hwnd.0 as isize));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        STATE.with(|s| *s.borrow_mut() = None);
    })?;
    let hwnd = rx.recv_timeout(Duration::from_secs(5)).map_err(|_| anyhow::anyhow!("the listener thread did not start"))??;
    Ok(Listener { hwnd, thread: parking_lot::Mutex::new(Some(thread)), own, start })
}

impl Listener {
    /// The listener's window: the owner of our own clipboard writes.
    pub fn owner(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }

    /// Call before our own paste writes the clipboard.
    pub fn begin_own_write(&self) {
        self.own.expecting.store(true, Ordering::Release);
    }

    /// Call after the write: remembers its sequence number.
    pub fn end_own_write(&self) {
        self.own.seq.store(crate::clipboard::sequence(), Ordering::Release);
        self.own.at_ms.store((self.start.elapsed().as_millis() as u64).max(1), Ordering::Release);
        self.own.expecting.store(false, Ordering::Release);
    }

    /// Tells the thread to stop (safe to call more than once, from any thread). It does NOT wait for it: the thread may be inside
    /// a read of another program's data (a slow or hung program renders its copy late), and the caller is the interface. The thread
    /// ends by itself once that read returns; one more item may reach the callback before it does.
    pub fn stop(&self) {
        let Some(t) = self.thread.lock().take() else { return };
        unsafe {
            let _ = PostMessageW(Some(self.owner()), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        drop(t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn during_our_write_everything_is_ours() {
        assert!(is_own(true, 0, None, 5));
    }

    #[test]
    fn after_our_write_old_numbers_within_two_seconds_are_ours_and_newer_ones_are_not() {
        assert!(is_own(false, 10, Some(100), 10));
        assert!(is_own(false, 10, Some(100), 9));
        assert!(!is_own(false, 10, Some(100), 11), "a copy made after ours");
        assert!(!is_own(false, 10, Some(2_001), 10), "too long ago");
        assert!(!is_own(false, 0, None, 3), "no write of ours yet");
    }

    #[test]
    fn the_sequence_number_may_wrap() {
        assert!(is_own(false, 2, Some(10), u32::MAX), "just before the wrap is older");
        assert!(!is_own(false, u32::MAX, Some(10), 1));
    }
}
