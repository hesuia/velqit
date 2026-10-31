//! OS integration: global hotkeys, key remapping, tray icon, pasting into other windows.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(not(windows))]
mod other;
#[cfg(not(windows))]
pub use self::other::*;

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
    TrayQuit,
}
