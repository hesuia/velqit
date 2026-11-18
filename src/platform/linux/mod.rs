//! Linux backend. Implemented: key remapping (`remap.rs`: evdev grab + uinput), single
//! instance with launch requests (`instance.rs`), autostart (`autostart.rs`) and window drag.
//! Hotkeys, tray, paste and window tracking are stubs. Put further Linux-specific code in
//! this directory.

mod autostart;
mod instance;
mod remap;

pub use autostart::{autostart_enabled, set_autostart};
pub use instance::ensure_single_instance;

use super::{Event, Waker};
use crate::model::{Settings, Source};
use crossbeam_channel::Sender;

pub struct Platform {
    remap: remap::Remapper,
}

impl Platform {
    pub fn start(wake: Waker, tx: Sender<Event>) -> Self {
        instance::serve(tx, wake);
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

pub const AUTOSTART_SUPPORTED: bool = true;

/// Nothing reports clipboard changes here yet, so the watcher polls.
pub const CLIPBOARD_IDLE_POLL: std::time::Duration = std::time::Duration::from_millis(400);

pub fn window_created() {}

/// Starts a compositor-driven move or resize of `window`. `hit` is a Win32 hit-test code
/// (see `ui/common.slint`): 2 = caption (move), 10..=17 = the resize edges and corners.
pub fn begin_window_drag(window: &slint::Window, hit: i32) {
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::window::ResizeDirection as D;
    let dir = match hit {
        2 => None,
        10 => Some(D::West),
        11 => Some(D::East),
        12 => Some(D::North),
        13 => Some(D::NorthWest),
        14 => Some(D::NorthEast),
        15 => Some(D::South),
        16 => Some(D::SouthWest),
        17 => Some(D::SouthEast),
        _ => return,
    };
    window.with_winit_window(|w| match dir {
        None => w.drag_window(),
        Some(d) => w.drag_resize_window(d),
    });
}

/// `Some(true)` when the foreground window belongs to this process; the stub never knows.
pub fn foreground_is_own() -> Option<bool> {
    None
}

pub fn initial_window_origin(_w: i32, _h: i32) -> Option<(i32, i32)> {
    None
}

pub fn raise_main_window(_center: bool) {}
