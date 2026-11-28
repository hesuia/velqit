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

use super::common::{Notifier, lock, parse_hotkeys, take_finished};
use super::{Event, Waker};
use crate::model::Settings;
use crate::remap::{Action, Capture};
use crossbeam_channel::{Receiver, Sender};
use hook::{CAPTURE, send, with_engine};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::SetWinEventHook;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Owned, w};

/// Asks the platform thread to take the queued hotkey requests.
const WM_APPLY_HOTKEYS: u32 = WM_APP + 1;

/// The window that was in the foreground when a hotkey was pressed: where a paste goes.
static PREV_WINDOW: AtomicIsize = AtomicIsize::new(0);
/// Set once by `Platform::start`; the hooks and window procedures have no other way to reach it.
static NOTIFIER: OnceLock<Notifier> = OnceLock::new();

/// Queues an event for the UI thread and wakes it.
fn emit(ev: Event) {
    if let Some(n) = NOTIFIER.get() {
        n.send(ev);
    }
}

/// Wakes the UI thread without an event.
fn wake() {
    if let Some(n) = NOTIFIER.get() {
        n.wake();
    }
}

pub struct Platform {
    thread_id: u32,
    hotkey_requests: Sender<hotkey::Request>,
}

impl Platform {
    /// Must be called on the main thread after the event loop has been created.
    pub fn start(wake: Waker, tx: Sender<Event>) -> Self {
        let _ = NOTIFIER.set(Notifier::new(tx, wake));
        window::unregister_raw_input();
        let (requests_tx, requests_rx) = crossbeam_channel::unbounded();
        let (id_tx, id_rx) = std::sync::mpsc::channel();
        std::thread::Builder::new().name("velqit-platform".into()).spawn(move || platform_thread(id_tx, requests_rx)).expect("spawn platform thread");
        let thread_id = id_rx.recv().unwrap_or(0);
        Platform { thread_id, hotkey_requests: requests_tx }
    }

    /// Posts a message without pointers to the platform thread.
    fn post(&self, msg: u32) {
        // SAFETY: the message carries no pointers.
        let _ = unsafe { PostThreadMessageW(self.thread_id, msg, WPARAM(0), LPARAM(0)) };
    }

    pub fn set_remap_paused(&self, paused: bool) {
        with_engine(|e| e.set_paused(paused));
    }

    /// Applies hotkeys and remaps; returns human-readable errors.
    pub fn apply(&self, settings: &Settings) -> Vec<String> {
        let mut errors = with_engine(|e| e.set_rules(&settings.remaps));
        let (hotkeys, parse_errors) = parse_hotkeys(&settings.hotkeys);
        errors.extend(parse_errors);
        // Registered by the platform thread (hotkeys belong to their thread); wait briefly for
        // its result. Requests are handled in order, so a late one cannot leave an older set.
        let (reply, result) = crossbeam_channel::bounded(1);
        if self.hotkey_requests.send(hotkey::Request { hotkeys, reply }).is_ok() {
            self.post(WM_APPLY_HOTKEYS);
            // On timeout the hotkeys are still registered later; only their errors are not shown.
            errors.extend(result.recv_timeout(Duration::from_millis(250)).unwrap_or_default());
        }
        errors
    }

    /// Switches back to the window that was active before our hotkey, and sends Ctrl+V (and
    /// `cursor_back` times Left, to put the caret back inside pasted text).
    pub fn paste_to_previous(&self, cursor_back: usize) {
        let prev = PREV_WINDOW.load(Ordering::Relaxed);
        let tap = |vk: u16| [Action::Temp(vk, true), Action::Temp(vk, false)];
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            if prev != 0 {
                // SAFETY: takes the handle by value; a window closed meanwhile only makes it fail.
                let _ = unsafe { SetForegroundWindow(HWND(prev as _)) };
                std::thread::sleep(Duration::from_millis(80));
            }
            let ctrl = VK_LCONTROL.0;
            let paste: Vec<Action> = [Action::Temp(ctrl, true)].into_iter().chain(tap(b'V' as u16)).chain([Action::Temp(ctrl, false)]).collect();
            send(&paste);
            if cursor_back > 0 {
                // Let the target finish pasting before the caret moves.
                std::thread::sleep(Duration::from_millis(120));
                let left: Vec<Action> = (0..cursor_back).flat_map(|_| tap(VK_LEFT.0)).collect();
                send(&left);
            }
        });
    }

    pub fn start_capture(&self) -> Result<(), String> {
        // Capture first, so no new output can start; then release the held ones, whose key-ups
        // the capture will swallow.
        *lock(&CAPTURE) = Some(Capture::default());
        hook::release_all();
        Ok(())
    }

    pub fn cancel_capture(&self) {
        *lock(&CAPTURE) = None;
    }

    /// Returns the recorded keys once every captured key has been released.
    pub fn poll_capture(&self) -> Option<Vec<u16>> {
        take_finished(&mut lock(&CAPTURE))
    }

    pub fn shutdown(&self) {
        hook::release_all();
        tray::remove_icon();
        self.post(WM_QUIT);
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
fn platform_thread(id_tx: std::sync::mpsc::Sender<u32>, hotkey_requests: Receiver<hotkey::Request>) {
    // Make sure the thread has a message queue before anyone posts to it.
    let mut msg = MSG::default();
    // SAFETY: `msg` is a valid out-pointer.
    let _ = unsafe { PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE) };
    // SAFETY: no arguments.
    let _ = id_tx.send(unsafe { GetCurrentThreadId() });

    // SAFETY: `keyboard_hook` has the HOOKPROC signature and lives for the whole program, and the
    // module handle is our own exe; the hook is owned here and removed once, by `Owned`, when
    // this thread ends.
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
    let mut registered = hotkey::Registered::default();

    // GetMessageW returns -1 on error, which `as_bool` would treat as a message.
    // SAFETY: `msg` is a valid out-pointer.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        match msg.message {
            WM_HOTKEY => {
                if let Some(action) = hotkey::action(msg.wParam.0) {
                    PREV_WINDOW.store(window::foreground_window().0 as isize, Ordering::Relaxed);
                    emit(Event::Hotkey(action));
                }
            }
            WM_APPLY_HOTKEYS => {
                for request in hotkey_requests.try_iter() {
                    let _ = request.reply.send(registered.replace(&request.hotkeys));
                }
            }
            // SAFETY: `msg` was just filled in by GetMessageW.
            _ => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }
}
