//! Tray icon window: menu, clipboard-change listener.

use super::hook::{ENGINE, lock};
use super::{Event, emit};
use crate::remap::Engine;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const WM_TRAY: u32 = WM_APP + 2;
const MENU_OPEN: usize = 1;
const MENU_QUIT: usize = 2;
const MENU_PAUSE_REMAP: usize = 3;
const MENU_PAUSE_CLIP: usize = 4;

pub(super) static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
/// Broadcast when Explorer (re)starts; the icon has to be added again then.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

pub(super) fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() },
        ..Default::default()
    };
    for (dst, src) in nid.szTip.iter_mut().zip("velqit".encode_utf16()) {
        *dst = src;
    }
    nid
}

unsafe extern "system" fn tray_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_CLIPBOARDUPDATE {
            crate::clipboard::notify();
            return LRESULT(0);
        }
        if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::Relaxed) {
            let _ = Shell_NotifyIconW(NIM_ADD, &tray_data(hwnd));
            return LRESULT(0);
        }
        if msg == WM_TRAY {
            match (lparam.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => emit(Event::TrayOpen),
                WM_RBUTTONUP => {
                    let Ok(menu) = CreatePopupMenu() else { return LRESULT(0) };
                    let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("開く"));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let remap_paused = lock(&ENGINE).as_ref().is_some_and(Engine::paused);
                    let checked = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
                    let _ = AppendMenuW(menu, MF_STRING | checked(remap_paused), MENU_PAUSE_REMAP, w!("キーリマップを一時停止"));
                    let _ = AppendMenuW(menu, MF_STRING | checked(crate::clipboard::is_paused()), MENU_PAUSE_CLIP, w!("クリップボード履歴を一時停止"));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("終了"));
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    // Required so the menu closes when clicking elsewhere.
                    let _ = SetForegroundWindow(hwnd);
                    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, hwnd, None);
                    let _ = DestroyMenu(menu);
                    match cmd.0 as usize {
                        MENU_OPEN => emit(Event::TrayOpen),
                        MENU_PAUSE_REMAP => emit(Event::TrayToggleRemap),
                        MENU_PAUSE_CLIP => emit(Event::TrayToggleClip),
                        MENU_QUIT => emit(Event::TrayQuit),
                        _ => {}
                    }
                }
                _ => {}
            }
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

pub(super) unsafe fn create_tray() -> Option<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let class = WNDCLASSW { lpfnWndProc: Some(tray_wndproc), hInstance: instance, lpszClassName: w!("VelqitTray"), ..Default::default() };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("VelqitTray"), w!("velqit"), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(instance), None).ok()?;
        TRAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        // Independent of the icon: clipboard changes are reported even if the taskbar is not up yet.
        if let Err(e) = windows::Win32::System::DataExchange::AddClipboardFormatListener(hwnd) {
            eprintln!("failed to listen for clipboard updates: {e}");
        }
        // May fail early at login before Explorer is ready; TaskbarCreated adds it later then.
        let _ = Shell_NotifyIconW(NIM_ADD, &tray_data(hwnd));
        Some(hwnd)
    }
}
