//! Linux backend. So far only key remapping is implemented (`remap.rs`: evdev grab +
//! uinput); hotkeys, tray, paste, autostart and window tracking are stubs. Put further
//! Linux-specific code in this directory.

mod remap;

use super::{Event, Waker};
use crate::model::{Settings, Source};
use crossbeam_channel::Sender;

pub struct Platform {
    remap: remap::Remapper,
}

impl Platform {
    pub fn start(_wake: Waker, _tx: Sender<Event>) -> Self {
        Platform { remap: remap::Remapper::new() }
    }

    /// Applies hotkeys and remaps; returns human-readable errors.
    pub fn apply(&self, settings: &Settings) -> Vec<String> {
        let mut errors = self.remap.apply(&settings.remaps);
        errors.push("このOSではホットキーは未対応です".into());
        errors
    }

    pub fn set_remap_paused(&self, paused: bool) {
        self.remap.set_paused(paused);
    }

    pub fn paste_to_previous(&self, _cursor_back: usize) {}

    pub fn start_capture(&self) {
        self.remap.start_capture();
    }

    pub fn cancel_capture(&self) {
        self.remap.cancel_capture();
    }

    pub fn poll_capture(&self) -> Option<Vec<u16>> {
        self.remap.poll_capture()
    }

    pub fn shutdown(&self) {
        self.remap.shutdown();
    }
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
pub const CLIPBOARD_IDLE_POLL: std::time::Duration = std::time::Duration::from_millis(400);

pub fn window_created() {}

pub fn begin_window_drag(_hit: i32) {}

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
