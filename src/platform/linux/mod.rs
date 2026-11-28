//! Linux backend. Implemented: key remapping and hotkeys (`remap.rs` / `hotkey.rs`: evdev grab +
//! uinput), tray (`tray.rs`: StatusNotifierItem), single instance with launch requests
//! (`instance.rs`), autostart (`autostart.rs`), window drag, and in X11 sessions paste,
//! foreground tracking, raising/centering and the clipboard source (`x11.rs`). Under Wayland
//! the X11 parts stay stubs. Put further Linux-specific code in this directory.

mod autostart;
mod device;
mod hotkey;
mod instance;
mod keymap;
mod remap;
mod tray;
mod x11;

pub use autostart::{autostart_enabled, set_autostart};
pub use instance::ensure_single_instance;
pub use x11::{clipboard_source, foreground_is_own, initial_window_origin, raise_main_window};

use super::common::{Notifier, parse_hotkeys};
use super::{Event, Waker};
use crate::model::Settings;
use crossbeam_channel::Sender;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Platform {
    remap: remap::Remapper,
    tray: Option<tray::Tray>,
    /// Mirrors the engine's pause state for the tray menu.
    remap_paused: Arc<AtomicBool>,
}

impl Platform {
    pub fn start(wake: Waker, tx: Sender<Event>) -> Self {
        let notifier = Notifier::new(tx, wake);
        instance::serve(notifier.clone());
        x11::init(notifier.clone());
        let remap_paused = Arc::new(AtomicBool::new(false));
        let tray = tray::Tray::spawn(notifier.clone(), remap_paused.clone());
        Platform { remap: remap::Remapper::new(notifier), tray, remap_paused }
    }

    /// Applies hotkeys and remaps; returns human-readable errors.
    pub fn apply(&self, settings: &Settings) -> Vec<String> {
        let (hotkeys, mut errors) = parse_hotkeys(&settings.hotkeys);
        errors.extend(self.remap.apply(&settings.remaps, hotkeys));
        errors
    }

    pub fn set_remap_paused(&self, paused: bool) {
        self.remap.set_paused(paused);
        self.remap_paused.store(paused, Ordering::Relaxed);
        if let Some(t) = &self.tray {
            t.refresh();
        }
    }

    pub fn paste_to_previous(&self, cursor_back: usize) {
        x11::paste(cursor_back);
    }

    pub fn start_capture(&self) -> Result<(), String> {
        self.remap.start_capture()
    }

    pub fn cancel_capture(&self) {
        self.remap.cancel_capture();
    }

    pub fn poll_capture(&self) -> Option<Vec<u16>> {
        self.remap.poll_capture()
    }

    pub fn shutdown(&self) {
        self.remap.shutdown();
        if let Some(t) = &self.tray {
            t.shutdown();
        }
    }
}

/// No Linux clipboard has a "do not record" marker like Windows' exclusion format.
pub fn clipboard_is_sensitive() -> bool {
    false
}

pub const AUTOSTART_SUPPORTED: bool = true;

/// How long the clipboard watcher sleeps when nothing wakes it. X11 reports every change (XFixes),
/// so polling is only a safety net there; elsewhere it is the only way to notice a change.
pub fn clipboard_idle_poll() -> std::time::Duration {
    std::time::Duration::from_millis(if x11::clipboard_events() { 5000 } else { 400 })
}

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
