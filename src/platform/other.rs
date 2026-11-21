//! Fallback for platforms without a native backend yet (Linux has its own backend in `linux/`).

use super::{Event, Waker};
use crate::model::{Settings, Source};
use crossbeam_channel::Sender;

pub struct Platform;

impl Platform {
    pub fn start(_wake: Waker, _tx: Sender<Event>) -> Self {
        Platform
    }

    /// Applies hotkeys and remaps; returns human-readable errors.
    pub fn apply(&self, _settings: &Settings) -> Vec<String> {
        vec!["このOSではホットキーとキーリマップは未対応です".into()]
    }

    pub fn set_remap_paused(&self, _paused: bool) {}

    pub fn paste_to_previous(&self, _cursor_back: usize) {}

    pub fn start_capture(&self) -> Result<(), String> {
        Ok(())
    }

    pub fn cancel_capture(&self) {}

    pub fn poll_capture(&self) -> Option<Vec<u16>> {
        None
    }

    pub fn shutdown(&self) {}
}

pub fn clipboard_is_sensitive() -> bool {
    false
}

/// The app that put the current content on the clipboard, and its window title.
pub fn clipboard_source() -> Source {
    Source::default()
}

pub const AUTOSTART_SUPPORTED: bool = false;

/// Nothing reports clipboard changes here yet, so the watcher polls.
pub fn clipboard_idle_poll() -> std::time::Duration {
    std::time::Duration::from_millis(400)
}

pub fn window_created() {}

pub fn begin_window_drag(_window: &slint::Window, _hit: i32) {}

pub fn ensure_single_instance() -> bool {
    true
}

pub fn autostart_enabled() -> bool {
    false
}

pub fn set_autostart(_enable: bool) -> Result<(), String> {
    Err("このOSでは未対応です".into())
}

/// `Some(true)` when the foreground window belongs to this process; the stub never knows.
pub fn foreground_is_own() -> Option<bool> {
    None
}

pub fn initial_window_origin(_w: i32, _h: i32) -> Option<(i32, i32)> {
    None
}

pub fn raise_main_window(_center: bool) {}
