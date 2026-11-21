//! Tray icon window: menu, clipboard-change listener.

use super::hook::{ENGINE, lock};
use super::{Event, emit};
use crate::remap::Engine;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Owned, PCWSTR, w};

const WM_TRAY: u32 = WM_APP + 2;
const MENU_OPEN: usize = 1;
const MENU_QUIT: usize = 2;
const MENU_PAUSE_REMAP: usize = 3;
const MENU_PAUSE_CLIP: usize = 4;

static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
/// Broadcast when Explorer (re)starts; the icon has to be added again then.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// The icon embedded in the exe (resource id 1, see build.rs); the stock icon if it is missing.
fn app_icon() -> HICON {
    // SAFETY: GetModuleHandleW(None) takes no pointers and returns this exe's handle; LoadIconW gets that handle and
    // resource id 1, an integer resource (MAKEINTRESOURCE), not a real pointer.
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        LoadIconW(Some(module.into()), PCWSTR(1 as _)).or_else(|_| LoadIconW(None, IDI_APPLICATION)).unwrap_or_default()
    }
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: app_icon(),
        ..Default::default()
    };
    for (dst, src) in nid.szTip.iter_mut().zip("velqit".encode_utf16()) {
        *dst = src;
    }
    nid
}

/// Adds the tray icon (again). Fails early at login before Explorer is ready.
fn add_icon(hwnd: HWND) {
    // SAFETY: the struct is fully initialized and only read during the call.
    let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &tray_data(hwnd)) };
}

/// Removes the tray icon of the tray window, if it was created.
pub(super) fn remove_icon() {
    let hwnd = TRAY_HWND.load(Ordering::Relaxed);
    if hwnd != 0 {
        // SAFETY: the struct is fully initialized and only read during the call.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &tray_data(HWND(hwnd as _))) };
    }
}

/// Shows the tray menu at the cursor and returns the chosen command (0 if none).
fn track_menu(hwnd: HWND) -> usize {
    // SAFETY: no arguments.
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else { return 0 };
    // SAFETY: the new menu is owned here and destroyed once, by `Owned`.
    let menu = unsafe { Owned::new(menu) };
    let remap_paused = lock(&ENGINE).as_ref().is_some_and(Engine::paused);
    let checked = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
    let items = [
        (MF_STRING, MENU_OPEN, w!("開く")),
        (MF_SEPARATOR, 0, PCWSTR::null()),
        (MF_STRING | checked(remap_paused), MENU_PAUSE_REMAP, w!("キーリマップを一時停止")),
        (MF_STRING | checked(crate::clipboard::is_paused()), MENU_PAUSE_CLIP, w!("クリップボード履歴を一時停止")),
        (MF_SEPARATOR, 0, PCWSTR::null()),
        (MF_STRING, MENU_QUIT, w!("終了")),
    ];
    let mut pt = POINT::default();
    // SAFETY: `menu` is a live menu, the labels are static NUL-terminated strings (or null for
    // separators), `pt` is a valid out-pointer and `hwnd` is our tray window.
    let cmd = unsafe {
        for (flags, id, label) in items {
            let _ = AppendMenuW(*menu, flags, id, label);
        }
        let _ = GetCursorPos(&mut pt);
        // Required so the menu closes when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        TrackPopupMenu(*menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, hwnd, None)
    };
    cmd.0 as usize
}

unsafe extern "system" fn tray_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_CLIPBOARDUPDATE {
        crate::clipboard::notify();
        return LRESULT(0);
    }
    if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::Relaxed) {
        add_icon(hwnd);
        return LRESULT(0);
    }
    if msg == WM_TRAY {
        match (lparam.0 & 0xFFFF) as u32 {
            WM_LBUTTONUP => emit(Event::TrayOpen),
            WM_RBUTTONUP => match track_menu(hwnd) {
                MENU_OPEN => emit(Event::TrayOpen),
                MENU_PAUSE_REMAP => emit(Event::TrayToggleRemap),
                MENU_PAUSE_CLIP => emit(Event::TrayToggleClip),
                MENU_QUIT => emit(Event::TrayQuit),
                _ => {}
            },
            _ => {}
        }
        return LRESULT(0);
    }
    // SAFETY: forwards the arguments this window procedure received unchanged.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Creates the hidden tray window on the calling thread (the platform thread, whose message loop
/// serves it), listens for clipboard changes and adds the icon.
pub(super) fn create_tray() -> Option<HWND> {
    // SAFETY: no arguments; the module handle of our own exe stays valid for the process lifetime.
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.ok()?.into();
    let class = WNDCLASSW { lpfnWndProc: Some(tray_wndproc), hInstance: instance, lpszClassName: w!("VelqitTray"), ..Default::default() };
    // SAFETY: `class` is fully initialized with static strings and a valid window procedure; the
    // window is created with static strings and no creation data.
    let hwnd = unsafe {
        RegisterClassW(&class);
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("VelqitTray"), w!("velqit"), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(instance), None).ok()?
    };
    TRAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    // SAFETY: the message name is a static NUL-terminated string.
    TASKBAR_CREATED.store(unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }, Ordering::Relaxed);
    // Independent of the icon: clipboard changes are reported even if the taskbar is not up yet.
    // SAFETY: `hwnd` is the window just created on this thread.
    if let Err(e) = unsafe { windows::Win32::System::DataExchange::AddClipboardFormatListener(hwnd) } {
        eprintln!("failed to listen for clipboard updates: {e}");
    }
    // May fail early at login before Explorer is ready; TaskbarCreated adds it later then.
    add_icon(hwnd);
    Some(hwnd)
}
