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

/// Raises the main window (found by its title among this thread's windows) above the others and
/// asks for the focus. `show()` alone does nothing when Slint already considers the window visible,
/// e.g. when it was only covered by another application's window.
pub fn raise_main_window() {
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
