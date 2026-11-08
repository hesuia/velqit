//! Minimal copy of velqit's Win32 side: one thread with a low-level keyboard hook,
//! a registered hotkey and a tray icon. It only counts keys; nothing is remapped.

use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU64, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const WM_TRAY: u32 = WM_APP + 2;
const MENU_OPEN: usize = 1;
const MENU_QUIT: usize = 2;
const HOTKEY_ID: i32 = 1;

pub static KEY_COUNT: AtomicU64 = AtomicU64::new(0);
pub static LAST_VK: AtomicU32 = AtomicU32::new(0);
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);

pub fn ensure_single_instance() -> bool {
    unsafe {
        let _ = CreateMutexW(None, true, w!("Local\\velqit-slint-proto"));
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// winit registers raw input, which stops WH_KEYBOARD_LL from being called.
pub fn unregister_raw_input() {
    use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
    let devices = [2u16, 6].map(|usage| RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: usage,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: HWND::default(),
    });
    if let Err(e) = unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) } {
        eprintln!("failed to unregister raw input: {e}");
    }
}

/// (working set, private bytes) in MB.
pub fn memory_mb() -> (f64, f64) {
    unsafe {
        let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        let ok = GetProcessMemoryInfo(GetCurrentProcess(), (&mut c as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(), c.cb);
        if ok.is_err() {
            return (0.0, 0.0);
        }
        (c.WorkingSetSize as f64 / 1048576.0, c.PrivateUsage as f64 / 1048576.0)
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            if matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
                KEY_COUNT.fetch_add(1, Ordering::Relaxed);
                LAST_VK.store(info.vkCode & 0xFF, Ordering::Relaxed);
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

unsafe extern "system" fn tray_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_TRAY {
            match (lparam.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => crate::on_show(),
                WM_RBUTTONUP => {
                    let menu = CreatePopupMenu().unwrap();
                    let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("開く"));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("終了"));
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = SetForegroundWindow(hwnd);
                    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, hwnd, None);
                    let _ = DestroyMenu(menu);
                    match cmd.0 as usize {
                        MENU_OPEN => crate::on_show(),
                        MENU_QUIT => crate::on_quit(),
                        _ => {}
                    }
                }
                _ => {}
            }
            return LRESULT(0);
        }
        let _ = wparam;
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe fn create_tray() -> Option<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(tray_wndproc),
            hInstance: instance,
            lpszClassName: w!("SlintProtoTray"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("SlintProtoTray"), w!("slint proto"), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(instance), None).ok()?;
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
            ..Default::default()
        };
        for (dst, src) in nid.szTip.iter_mut().zip("velqit slint proto".encode_utf16()) {
            *dst = src;
        }
        if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
            return None;
        }
        TRAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        Some(hwnd)
    }
}

/// Runs the hook, the hotkey (Ctrl+Alt+J) and the tray on a dedicated thread.
pub fn start() {
    std::thread::spawn(|| unsafe {
        let module = GetModuleHandleW(None).ok().map(HINSTANCE::from);
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0);
        if hook.is_err() {
            eprintln!("keyboard hook failed: {hook:?}");
        }
        let _tray = create_tray();
        if RegisterHotKey(None, HOTKEY_ID, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 'J' as u32).is_err() {
            eprintln!("hotkey Ctrl+Alt+J is taken");
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_HOTKEY {
                crate::on_show();
            } else {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
}
