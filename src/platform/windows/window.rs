//! Window helpers: drag, foreground tracking, raising, raw-input workaround.

use super::{Event, emit};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::*;

/// The foreground window (invalid while there is none).
pub(super) fn foreground_window() -> HWND {
    // SAFETY: no arguments; only reads the current foreground window.
    unsafe { GetForegroundWindow() }
}

/// Process id of the window's owner, 0 for an invalid or vanished window.
pub(super) fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    if !hwnd.is_invalid() {
        // SAFETY: `pid` is a valid out-pointer; a stale handle only makes the call fail.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    }
    pid
}

/// Whether the window belongs to this process.
fn is_own(hwnd: HWND) -> bool {
    !hwnd.is_invalid() && window_pid(hwnd) == std::process::id()
}

pub(super) fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: the buffer is passed as a slice, so its length bounds the write.
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    let title = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    title.trim().chars().take(200).collect()
}

/// The primary monitor's work area (the screen minus the taskbar).
fn work_area() -> Option<RECT> {
    let mut work = RECT::default();
    // SAFETY: SPI_GETWORKAREA writes one RECT to the pointer, which points at `work`.
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.ok()?;
    Some(work)
}

/// Top-left position that centers a `w` x `h` window in `area`.
fn centered_in(area: RECT, w: i32, h: i32) -> (i32, i32) {
    (area.left + ((area.right - area.left) - w) / 2, area.top + ((area.bottom - area.top) - h) / 2)
}

/// Starts a native move/resize drag of the foreground window (ours, since the user just clicked it;
/// `_window` is only needed by other backends). `hit` is a Win32 hit-test code: 2 = caption (move),
/// 10..=17 = the resize edges and corners.
pub fn begin_window_drag(_window: &slint::Window, hit: i32) {
    let hwnd = foreground_window();
    // Focus may have moved since the click; never start a drag on another application's window.
    if !is_own(hwnd) {
        return;
    }
    let mut pt = POINT::default();
    // SAFETY: `pt` is a valid out-pointer.
    let _ = unsafe { GetCursorPos(&mut pt) };
    // The move/size loop needs the screen position of the click in lParam (as winit's drag_window does).
    let pos = ((pt.y as u16 as u32) << 16) | (pt.x as u16 as u32);
    // SAFETY: plain calls without pointers; the message carries only integers.
    unsafe {
        let _ = ReleaseCapture();
        let _ = PostMessageW(Some(hwnd), WM_NCLBUTTONDOWN, WPARAM(hit as usize), LPARAM(pos as isize));
    }
}

/// Whether the foreground window belongs to this process (`None` while there is none).
pub fn foreground_is_own() -> Option<bool> {
    let hwnd = foreground_window();
    (!hwnd.is_invalid()).then(|| is_own(hwnd))
}

/// Top-left position that centers a window of `w` x `h` (96-dpi pixels, scaled here by the system
/// DPI) in the primary work area. Used before the first show: Slint creates the native window
/// later, from the event loop, so `raise_main_window` cannot find it yet.
pub fn initial_window_origin(w: i32, h: i32) -> Option<(i32, i32)> {
    use windows::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, LOGPIXELSX, ReleaseDC};
    // SAFETY: the screen DC is only read and released right away by the same call that got it.
    let dpi = unsafe {
        let dc = GetDC(None);
        if dc.is_invalid() {
            96
        } else {
            let dpi = GetDeviceCaps(Some(dc), LOGPIXELSX);
            ReleaseDC(None, dc);
            dpi
        }
    };
    let dpi = if dpi > 0 { dpi } else { 96 };
    Some(centered_in(work_area()?, w * dpi / 96, h * dpi / 96))
}

/// The top-level window of this thread titled "velqit" (the main window), if it exists.
fn find_main_window() -> Option<HWND> {
    unsafe extern "system" fn find(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        if window_title(hwnd) == "velqit" {
            // SAFETY: `lparam` is the `&mut HWND` passed below, alive for the whole enumeration.
            unsafe { *(lparam.0 as *mut HWND) = hwnd };
            return windows::core::BOOL(0);
        }
        windows::core::BOOL(1)
    }
    let mut main = HWND::default();
    // SAFETY: `find` writes only through the pointer to `main`, which outlives the call.
    let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(find), LPARAM(&mut main as *mut HWND as isize)) };
    (!main.is_invalid()).then_some(main)
}

/// Raises the main window (found by its title among this thread's windows) above the others and
/// asks for the focus. `show()` alone does nothing when Slint already considers the window visible,
/// e.g. when it was only covered by another application's window. With `center` the window is
/// first moved (never resized) to the middle of the primary work area, so it opens at a fixed
/// place. The very first show is placed by `initial_window_origin` instead.
pub fn raise_main_window(center: bool) {
    let Some(main) = find_main_window() else { return };
    // SAFETY: `main` is a window of this thread; the calls take it by value and `rc` is a valid
    // out-pointer.
    unsafe {
        if IsIconic(main).as_bool() {
            let _ = ShowWindow(main, SW_RESTORE);
        }
        let mut rc = RECT::default();
        if center
            && GetWindowRect(main, &mut rc).is_ok()
            && let Some(work) = work_area()
        {
            let (x, y) = centered_in(work, rc.right - rc.left, rc.bottom - rc.top);
            let _ = SetWindowPos(main, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        let _ = SetWindowPos(main, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        let _ = SetWindowPos(main, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        let _ = SetForegroundWindow(main);
    }
}

/// WinEvent callback: reports foreground window changes (no polling needed). Runs on the platform
/// thread through its message loop.
pub(super) unsafe extern "system" fn foreground_changed(_hook: HWINEVENTHOOK, _event: u32, hwnd: HWND, _object: i32, _child: i32, _thread: u32, _time: u32) {
    if !hwnd.is_invalid() {
        emit(Event::ForegroundChanged { own: is_own(hwnd) });
    }
}

/// winit registers the process for raw keyboard/mouse input, which stops our low-level
/// keyboard hook from being called. winit only uses window messages, so drop the registration.
pub(super) fn unregister_raw_input() {
    use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
    let devices = [2u16, 6].map(|usage| RAWINPUTDEVICE {
        usUsagePage: 1, // generic desktop: 2 = mouse, 6 = keyboard
        usUsage: usage,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: HWND::default(),
    });
    // SAFETY: `devices` is a slice of initialized structs and the size matches their type.
    if let Err(e) = unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) } {
        eprintln!("failed to unregister raw input: {e}");
    }
}
