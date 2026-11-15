//! Window helpers: drag, foreground tracking, raising, raw-input workaround.

use super::{Event, emit};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::*;

pub(super) fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    if !hwnd.is_invalid() {
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    }
    pid
}

pub(super) fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    let title = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    title.trim().chars().take(200).collect()
}

/// Starts a native move/resize drag of the foreground window (ours, since the user just clicked it).
/// `hit` is a Win32 hit-test code: 2 = caption (move), 10..=17 = the resize edges and corners.
pub fn begin_window_drag(hit: i32) {
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, PostMessageW, WM_NCLBUTTONDOWN};
    unsafe {
        let hwnd = GetForegroundWindow();
        // Focus may have moved since the click; never start a drag on another application's window.
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if hwnd.is_invalid() || pid != std::process::id() {
            return;
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // The move/size loop needs the screen position of the click in lParam (as winit's drag_window does).
        let pos = ((pt.y as u16 as u32) << 16) | (pt.x as u16 as u32);
        let _ = ReleaseCapture();
        let _ = PostMessageW(Some(hwnd), WM_NCLBUTTONDOWN, WPARAM(hit as usize), LPARAM(pos as isize));
    }
}

/// Whether the foreground window belongs to this process (`None` while there is none).
pub fn foreground_is_own() -> Option<bool> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        Some(pid == std::process::id())
    }
}

/// Top-left position that centers a window of `w` x `h` (96-dpi pixels, scaled here by the system
/// DPI) in the primary work area. Used before the first show: Slint creates the native window
/// later, from the event loop, so `raise_main_window` cannot find it yet.
pub fn initial_window_origin(w: i32, h: i32) -> Option<(i32, i32)> {
    use windows::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, LOGPIXELSX, ReleaseDC};
    unsafe {
        let dc = GetDC(None);
        let dpi = if dc.is_invalid() { 96 } else { GetDeviceCaps(Some(dc), LOGPIXELSX) };
        if !dc.is_invalid() {
            ReleaseDC(None, dc);
        }
        let dpi = if dpi > 0 { dpi } else { 96 };
        let (w, h) = (w * dpi / 96, h * dpi / 96);
        let mut work = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).ok()?;
        Some((work.left + ((work.right - work.left) - w) / 2, work.top + ((work.bottom - work.top) - h) / 2))
    }
}

/// Raises the main window (found by its title among this thread's windows) above the others and
/// asks for the focus. `show()` alone does nothing when Slint already considers the window visible,
/// e.g. when it was only covered by another application's window. With `center` the window is
/// first moved (never resized) to the middle of the primary work area, so it opens at a fixed
/// place. The very first show is placed by `initial_window_origin` instead.
pub fn raise_main_window(center: bool) {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe extern "system" fn find(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        unsafe {
            if window_title(hwnd) == "velqit" {
                *(lparam.0 as *mut HWND) = hwnd;
                return windows::core::BOOL(0);
            }
        }
        windows::core::BOOL(1)
    }
    unsafe {
        let mut main = HWND::default();
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(find), LPARAM(&mut main as *mut HWND as isize));
        if main.is_invalid() {
            return;
        }
        if IsIconic(main).as_bool() {
            let _ = ShowWindow(main, SW_RESTORE);
        }
        if center {
            let mut rc = RECT::default();
            let mut work = RECT::default();
            if GetWindowRect(main, &mut rc).is_ok()
                && SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok()
            {
                let x = work.left + ((work.right - work.left) - (rc.right - rc.left)) / 2;
                let y = work.top + ((work.bottom - work.top) - (rc.bottom - rc.top)) / 2;
                let _ = SetWindowPos(main, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        let _ = SetWindowPos(main, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        let _ = SetWindowPos(main, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        let _ = SetForegroundWindow(main);
    }
}

/// WinEvent callback: reports foreground window changes (no polling needed). Runs on the platform
/// thread through its message loop.
pub(super) unsafe extern "system" fn foreground_changed(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    if hwnd.is_invalid() {
        return;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    emit(Event::ForegroundChanged { own: pid == std::process::id() });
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
    if let Err(e) = unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) } {
        eprintln!("failed to unregister raw input: {e}");
    }
}
