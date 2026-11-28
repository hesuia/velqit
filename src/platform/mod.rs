//! OS integration: global hotkeys, key remapping, tray icon, pasting into other windows.

#[cfg(any(windows, target_os = "linux"))]
mod common;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as backend;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use self::linux as backend;

#[cfg(not(any(windows, target_os = "linux")))]
mod other;
#[cfg(not(any(windows, target_os = "linux")))]
use self::other as backend;

// The contract every backend must fulfil. Listing it explicitly (instead of a glob) means a missing
// or renamed item fails to compile on that target, and backend internals do not leak out.
pub use backend::{
    AUTOSTART_SUPPORTED, Platform, autostart_enabled, begin_window_drag, clipboard_idle_poll, clipboard_is_sensitive, clipboard_source, ensure_single_instance,
    foreground_is_own, initial_window_origin, raise_main_window, set_autostart, window_created,
};

/// Called from background threads after they queue something for the UI thread.
/// The UI layer decides what it does (Slint: `invoke_from_event_loop`).
pub type Waker = std::sync::Arc<dyn Fn() + Send + Sync>;

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HotkeyAction {
    Clipboard,
    Snippets,
    NewNote,
}

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub enum Event {
    Hotkey(HotkeyAction),
    TrayOpen,
    /// Tray menu: toggle pausing of key remapping / clipboard recording.
    TrayToggleRemap,
    TrayToggleClip,
    TrayQuit,
    /// The foreground window changed; `own` is true when it belongs to this process.
    ForegroundChanged {
        own: bool,
    },
}
