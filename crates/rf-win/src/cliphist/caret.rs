//! Where the text cursor is, to put the clipboard panel next to it (issue 2920: Windows' own panel opens far from the field in shell
//! mode). Three tries, each only a better or worse position, never a reason not to open: the classic caret of the window in front
//! (`GetGUIThreadInfo`), then UI Automation's focused element (Chromium, Electron, WPF and Store apps draw their own caret), then the
//! pointer. The placement itself is a pure function with tests.

use std::time::Duration;

/// What UI Automation may take before it is given up on.
const UIA_BUDGET_MS: u64 = 150;
/// Gap between the anchor and the panel, in device pixels.
const GAP: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorKind {
    /// The caret's own rectangle.
    Caret,
    /// The focused field's rectangle (the panel goes under its left edge).
    Field,
    /// A point: the pointer.
    Pointer,
    /// Nothing is known: the panel goes to the middle of the work area.
    Unknown,
}

/// `rect` is `(left, top, right, bottom)` in device pixels, screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub rect: (i32, i32, i32, i32),
    pub kind: AnchorKind,
}

/// The top-left corner for a panel of `size` (width, height) next to `anchor`, inside `work` (the work area of the anchor's monitor,
/// `(left, top, right, bottom)`): below the anchor, above it when the bottom would leave the work area, clamped to the work area.
/// When nothing is known the panel is centred.
pub fn place(anchor: &Anchor, size: (i32, i32), work: (i32, i32, i32, i32)) -> (i32, i32) {
    let (wl, wt, wr, wb) = work;
    let (w, h) = size;
    let clamp_x = |x: i32| x.min(wr - w).max(wl);
    if anchor.kind == AnchorKind::Unknown {
        return (clamp_x(wl + (wr - wl - w) / 2), (wt + (wb - wt - h) / 2).max(wt));
    }
    let (l, t, _r, b) = anchor.rect;
    let mut y = b + GAP;
    if y + h > wb {
        let above = t - GAP - h;
        y = if above >= wt { above } else { wb - h };
    }
    (clamp_x(l), y.max(wt))
}

/// The scale (1.0 at 96 dpi) and the work area `(left, top, right, bottom)`, in device pixels, of the monitor that holds the point.
pub fn monitor_at(x: i32, y: i32) -> Option<(f32, (i32, i32, i32, i32))> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(m, &mut mi).as_bool() {
            return None;
        }
        let (mut dx, mut dy) = (96u32, 96u32);
        let scale = if GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 { dx as f32 / 96.0 } else { 1.0 };
        Some((scale, (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom)))
    }
}

/// Finds where to put the panel for the window in front. Never waits longer than about 200 ms.
pub fn find_anchor(foreground: isize) -> Anchor {
    if let Some(rect) = classic_caret(foreground) {
        return Anchor { rect, kind: AnchorKind::Caret };
    }
    if let Some(rect) = uia_field() {
        // (issue 4352: with no text field focused the focused element is the desktop or the whole
        // window, and a panel placed under its left edge lands in the lower left corner. That is
        // not a field to sit next to, so the pointer below is the better anchor.)
        let screen_sized = monitor_at((rect.0 + rect.2) / 2, (rect.1 + rect.3) / 2).is_some_and(|(_, work)| covers_work_area(rect, work));
        if !screen_sized {
            return Anchor { rect, kind: AnchorKind::Field };
        }
    }
    use windows::Win32::Foundation::POINT;
    let mut p = POINT::default();
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) }.is_ok() {
        return Anchor { rect: (p.x, p.y, p.x, p.y), kind: AnchorKind::Pointer };
    }
    Anchor { rect: (0, 0, 0, 0), kind: AnchorKind::Unknown }
}

/// Whether `rect` covers (nearly) the whole work area: the desktop or a maximised window standing
/// in for a focused field, rather than a field itself. A large editor area stays a field because
/// the window around it keeps it short of the full width or the full height.
fn covers_work_area(rect: (i32, i32, i32, i32), work: (i32, i32, i32, i32)) -> bool {
    let (w, h) = (i64::from(rect.2 - rect.0), i64::from(rect.3 - rect.1));
    let (ww, wh) = (i64::from(work.2 - work.0), i64::from(work.3 - work.1));
    ww > 0 && wh > 0 && w * 100 >= ww * 98 && h * 100 >= wh * 98
}

/// The caret of the window's UI thread, when the program uses the system caret (Notepad, the classic edit controls).
fn classic_caret(foreground: isize) -> Option<(i32, i32, i32, i32)> {
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{GUITHREADINFO, GetGUIThreadInfo, GetWindowThreadProcessId};
    unsafe {
        let tid = GetWindowThreadProcessId(HWND(foreground as *mut _), None);
        if tid == 0 {
            return None;
        }
        let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        GetGUIThreadInfo(tid, &mut gti).ok()?;
        let r = gti.rcCaret;
        if gti.hwndCaret.0.is_null() || (r.right <= r.left && r.bottom <= r.top) {
            return None;
        }
        let mut tl = POINT { x: r.left, y: r.top };
        let mut br = POINT { x: r.right, y: r.bottom };
        if !ClientToScreen(gti.hwndCaret, &mut tl).as_bool() || !ClientToScreen(gti.hwndCaret, &mut br).as_bool() {
            return None;
        }
        Some((tl.x, tl.y, br.x, br.y))
    }
}

/// The focused element's rectangle by UI Automation, on a thread of its own with a time budget: a program that does not answer
/// costs the budget and nothing more (the late answer is dropped).
fn uia_field() -> Option<(i32, i32, i32, i32)> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("rf-clipcaret".into())
        .spawn(move || {
            let _ = tx.send(uia_focused_rect());
        })
        .ok()?;
    rx.recv_timeout(Duration::from_millis(UIA_BUDGET_MS)).ok().flatten()
}

fn uia_focused_rect() -> Option<(i32, i32, i32, i32)> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};
    unsafe {
        let inited = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let rect = (|| {
            let auto: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let el = auto.GetFocusedElement().ok()?;
            let r = el.CurrentBoundingRectangle().ok()?;
            (r.right > r.left && r.bottom > r.top).then_some((r.left, r.top, r.right, r.bottom))
        })();
        if inited {
            CoUninitialize();
        }
        rect
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: (i32, i32, i32, i32) = (0, 0, 1920, 1040);
    const PANEL: (i32, i32) = (360, 480);

    fn caret(l: i32, t: i32, r: i32, b: i32) -> Anchor {
        Anchor { rect: (l, t, r, b), kind: AnchorKind::Caret }
    }

    #[test]
    fn below_the_caret_when_there_is_room() {
        assert_eq!(place(&caret(500, 300, 502, 320), PANEL, WORK), (500, 324));
    }

    #[test]
    fn flips_above_at_the_bottom() {
        // 1000 + 4 + 480 would leave the work area: the panel goes above the caret's top
        assert_eq!(place(&caret(500, 980, 502, 1000), PANEL, WORK), (500, 980 - 4 - 480));
    }

    #[test]
    fn clamped_to_the_work_area_right_edge() {
        assert_eq!(place(&caret(1800, 300, 1802, 320), PANEL, WORK).0, 1920 - 360);
    }

    #[test]
    fn second_monitor_with_negative_origin() {
        let work = (-1920, 0, 0, 1040);
        assert_eq!(place(&caret(-100, 300, -98, 320), PANEL, work), (-360, 324));
        assert_eq!(place(&caret(-1900, 300, -1898, 320), PANEL, work).0, -1900);
        assert_eq!(place(&caret(-2000, 300, -1998, 320), PANEL, work).0, -1920, "an anchor left of the work area is pulled in");
    }

    #[test]
    fn a_screen_sized_focused_element_is_not_a_field() {
        // the desktop itself, taller than the work area by the taskbar, and a maximised window
        assert!(covers_work_area((0, 0, 1920, 1080), WORK));
        assert!(covers_work_area((0, 0, 1920, 1040), WORK));
        // a large editor area inside a maximised window and an ordinary field stay fields
        assert!(!covers_work_area((300, 80, 1920, 1000), WORK));
        assert!(!covers_work_area((500, 300, 900, 330), WORK));
        // the same on a second monitor left of the first
        assert!(covers_work_area((-1920, 0, 0, 1080), (-1920, 0, 0, 1040)));
    }

    #[test]
    fn pointer_fallback_centres_on_the_work_area_when_nothing_is_known() {
        let a = Anchor { rect: (0, 0, 0, 0), kind: AnchorKind::Unknown };
        assert_eq!(place(&a, PANEL, WORK), ((1920 - 360) / 2, (1040 - 480) / 2));
    }

    #[test]
    fn a_pointer_anchor_goes_just_under_the_pointer_and_never_off_the_top() {
        let a = Anchor { rect: (700, 500, 700, 500), kind: AnchorKind::Pointer };
        assert_eq!(place(&a, PANEL, WORK), (700, 504));
        // no room above or below: the panel is held to the top of the work area, never above it
        let tiny = (0, 0, 1920, 300);
        let b = Anchor { rect: (700, 100, 700, 100), kind: AnchorKind::Pointer };
        assert_eq!(place(&b, PANEL, tiny).1, 0);
    }
}
