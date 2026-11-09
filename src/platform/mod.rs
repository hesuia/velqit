//! OS integration: global hotkeys, key remapping, tray icon, pasting into other windows.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(not(windows))]
mod other;
#[cfg(not(windows))]
pub use self::other::*;

/// Called from background threads after they queue something for the UI thread.
/// The UI layer decides what it does (Slint: `invoke_from_event_loop`).
pub type Waker = std::sync::Arc<dyn Fn() + Send + Sync>;

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HotkeyAction {
    Clipboard,
    Snippets,
    NewNote,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug)]
pub enum Event {
    Hotkey(HotkeyAction),
    TrayOpen,
    /// Tray menu: toggle pausing of key remapping / clipboard recording.
    TrayToggleRemap,
    TrayToggleClip,
    TrayQuit,
    /// The foreground window changed; `own` is true when it belongs to this process.
    ForegroundChanged { own: bool },
}
