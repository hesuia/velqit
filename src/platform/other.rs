//! Fallback for platforms without a native backend yet (Linux support is planned).

use super::Event;
use crate::model::Settings;
use crossbeam_channel::Sender;

pub struct Platform;

impl Platform {
    pub fn start(_ctx: eframe::egui::Context, _tx: Sender<Event>) -> Self {
        Platform
    }

    /// Applies hotkeys and remaps; returns human-readable errors.
    pub fn apply(&self, _settings: &Settings) -> Vec<String> {
        vec!["このOSではホットキーとキーリマップは未対応です".into()]
    }

    pub fn paste_to_previous(&self) {}

    pub fn start_capture(&self) {}

    pub fn cancel_capture(&self) {}

    pub fn poll_capture(&self) -> Option<Vec<u16>> {
        None
    }

    pub fn shutdown(&self) {}
}

pub fn clipboard_is_sensitive() -> bool {
    false
}

/// Executable name (lower case) of the app that owns the clipboard, if known.
pub fn clipboard_source_exe() -> Option<String> {
    None
}

pub fn ensure_single_instance() -> bool {
    true
}

pub fn autostart_enabled() -> bool {
    false
}

pub fn set_autostart(_enable: bool) -> Result<(), String> {
    Err("このOSでは未対応です".into())
}
