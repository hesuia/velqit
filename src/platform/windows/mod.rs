//! Win32 backend. A dedicated thread owns the low-level keyboard hook, the registered
//! hotkeys and the tray icon window, and runs their message loop.

mod autostart;
mod clipboard_owner;
mod hook;
mod hotkey;
mod tray;
mod window;

pub use autostart::{autostart_enabled, set_autostart};
pub use clipboard_owner::{clipboard_is_sensitive, clipboard_source};
pub use window::{begin_window_drag, foreground_is_own, initial_window_origin, raise_main_window};

use super::{Event, HotkeyAction, Waker};
use crate::model::Settings;
use crate::remap::Capture;
use crate::remap::{Action, Engine};
use crossbeam_channel::Sender;
use hook::{CAPTURE, ENGINE, send};
use hotkey::{HOTKEY_REPLY, WANTED_HOTKEYS};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::SetWinEventHook;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Owned, w};

const WM_APPLY_HOTKEYS: u32 = WM_APP + 1;

static PREV_WINDOW: AtomicIsize = AtomicIsize::new(0);
static EVENTS: OnceLock<(Sender<Event>, Waker)> = OnceLock::new();

pub struct Platform {
    thread_id: AtomicU32,
}

pub(super) fn emit(ev: Event) {
    if let Some((tx, wake)) = EVENTS.get() {
        let _ = tx.send(ev);
        wake();
    }
}

impl Platform {
    /// Must be called on the main thread after the event loop has been created.
    pub fn start(wake: Waker, tx: Sender<Event>) -> Self {
        let _ = EVENTS.set((tx, wake));
        window::unregister_raw_input();
        let (id_tx, id_rx) = std::sync::mpsc::channel();
        std::thread::Builder::new().name("velqit-platform".into()).spawn(move || platform_thread(id_tx)).expect("spawn platform thread");
        let thread_id = id_rx.recv().unwrap_or(0);
        Platform { thread_id: AtomicU32::new(thread_id) }
    }

    pub fn set_remap_paused(&self, paused: bool) {
        hook::lock(&ENGINE).get_or_insert_with(Engine::new).set_paused(paused);
    }

    pub fn apply(&self, settings: &Settings) -> Vec<String> {
        let mut errors = hook::lock(&ENGINE).get_or_insert_with(Engine::new).set_rules(&settings.remaps);

        let hk = &settings.hotkeys;
        *hook::lock(&WANTED_HOTKEYS) =
            vec![(HotkeyAction::Clipboard, hk.clipboard.clone()), (HotkeyAction::Snippets, hk.snippets.clone()), (HotkeyAction::NewNote, hk.new_note.clone())];
        // Hotkeys belong to the thread that registers them, so let the platform thread do it
        // and wait briefly for its result.
        let (tx, rx) = std::sync::mpsc::channel();
        *hook::lock(&HOTKEY_REPLY) = Some(tx);
        let tid = self.thread_id.load(Ordering::Relaxed);
        // SAFETY: the message carries no pointers.
        let _ = unsafe { PostThreadMessageW(tid, WM_APPLY_HOTKEYS, WPARAM(0), LPARAM(0)) };
        // On timeout the hotkeys are still registered later; only their errors are not shown.
        errors.extend(rx.recv_timeout(Duration::from_millis(250)).unwrap_or_default());
        errors
    }

    /// Switches back to the window that was active before our hotkey, and sends Ctrl+V.
    pub fn paste_to_previous(&self, cursor_back: usize) {
        let prev = PREV_WINDOW.load(Ordering::Relaxed);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            if prev != 0 {
                // SAFETY: takes the handle by value; a window closed meanwhile only makes it fail.
                let _ = unsafe { SetForegroundWindow(HWND(prev as _)) };
                std::thread::sleep(Duration::from_millis(80));
            }
            let v = b'V' as u16;
            send(&[Action::Temp(VK_LCONTROL.0, true), Action::Temp(v, true), Action::Temp(v, false), Action::Temp(VK_LCONTROL.0, false)]);
            if cursor_back > 0 {
                // Let the target finish pasting before the caret moves.
                std::thread::sleep(Duration::from_millis(120));
                let left: Vec<Action> = (0..cursor_back).flat_map(|_| [Action::Temp(VK_LEFT.0, true), Action::Temp(VK_LEFT.0, false)]).collect();
                send(&left);
            }
        });
    }

    pub fn start_capture(&self) -> Result<(), String> {
        // Capture first, so no new output can start; then release the held ones, whose key-ups
        // the capture will swallow.
        *hook::lock(&CAPTURE) = Some(Capture::default());
        hook::release_all();
        Ok(())
    }

    pub fn cancel_capture(&self) {
        *hook::lock(&CAPTURE) = None;
    }

    /// Returns the recorded keys once every captured key has been released.
    pub fn poll_capture(&self) -> Option<Vec<u16>> {
        let mut cap = hook::lock(&CAPTURE);
        if cap.as_ref().is_some_and(|c| c.done) {
            return cap.take().map(|c| c.keys);
        }
        None
    }

    pub fn shutdown(&self) {
        hook::release_all();
        tray::remove_icon();
        // SAFETY: the message carries no pointers.
        let _ = unsafe { PostThreadMessageW(self.thread_id.load(Ordering::Relaxed), WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

/// Returns false if another instance is already running.
pub fn ensure_single_instance() -> bool {
    // SAFETY: the name is a static NUL-terminated string. The handle is intentionally leaked:
    // the mutex must live as long as the process.
    let _ = unsafe { CreateMutexW(None, true, w!("Local\\velqit-single-instance")) };
    // SAFETY: reads this thread's last error, set by the call above.
    (unsafe { GetLastError() }) != ERROR_ALREADY_EXISTS
}

/// Whether the OS can start velqit at login (a registry Run key).
pub const AUTOSTART_SUPPORTED: bool = true;

/// How long the clipboard watcher sleeps between polls when nothing wakes it: the platform thread
/// reports every change (`WM_CLIPBOARDUPDATE`), so polling is only a safety net.
pub fn clipboard_idle_poll() -> std::time::Duration {
    std::time::Duration::from_millis(5000)
}

/// Call after creating or showing a window: winit may register raw input once more.
pub fn window_created() {
    window::unregister_raw_input();
}

/// Body of the platform thread: installs the hooks and the tray window, then runs the message loop
/// that serves them until `WM_QUIT`.
fn platform_thread(id_tx: std::sync::mpsc::Sender<u32>) {
    // Make sure the thread has a message queue before anyone posts to it.
    let mut msg = MSG::default();
    // SAFETY: `msg` is a valid out-pointer.
    let _ = unsafe { PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE) };
    // SAFETY: no arguments.
    let _ = id_tx.send(unsafe { GetCurrentThreadId() });

    // SAFETY: `keyboard_hook` has the HOOKPROC signature and lives for the whole program, and the
    // module handle is our own exe; the hook
    // is owned here and removed once, by `Owned`, when this thread ends.
    let _hook =
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook::keyboard_hook), GetModuleHandleW(None).ok().map(HINSTANCE::from), 0).map(|h| Owned::new(h)) };
    if let Err(e) = &_hook {
        eprintln!("keyboard hook failed: {e}");
    }
    // SAFETY: `foreground_changed` has the WINEVENTPROC signature and lives for the whole program;
    // out-of-context events are delivered through this thread's message loop. The hook is owned
    // here and removed once, by `Owned`.
    let _fg_hook = unsafe {
        Owned::new(SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(window::foreground_changed), 0, 0, WINEVENT_OUTOFCONTEXT))
    };
    let _tray = tray::create_tray();
    let mut registered = Vec::new();

    // GetMessageW returns -1 on error, which `as_bool` would treat as a message.
    // SAFETY: `msg` is a valid out-pointer.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        match msg.message {
            WM_HOTKEY => {
                PREV_WINDOW.store(window::foreground_window().0 as isize, Ordering::Relaxed);
                let action = match msg.wParam.0 {
                    1 => HotkeyAction::Clipboard,
                    2 => HotkeyAction::Snippets,
                    _ => HotkeyAction::NewNote,
                };
                emit(Event::Hotkey(action));
            }
            WM_APPLY_HOTKEYS => hotkey::register_hotkeys(&mut registered),
            // SAFETY: `msg` was just filled in by GetMessageW.
            _ => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }
}
