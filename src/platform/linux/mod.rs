//! Linux backend. Implemented: key remapping and hotkeys (`remap.rs` / `hotkey.rs`: evdev grab +
//! uinput), tray (`tray.rs`: StatusNotifierItem), single instance with launch requests
//! (`instance.rs`), autostart (`autostart.rs`), window drag, and in X11 sessions paste,
//! foreground tracking, raising/centering and the clipboard source (`x11.rs`). Under Wayland
//! the X11 parts stay stubs. Put further Linux-specific code in this directory.

mod autostart;
mod hotkey;
mod instance;
mod remap;
mod tray;
mod x11;

pub use autostart::{autostart_enabled, set_autostart};
pub use instance::ensure_single_instance;

use super::{Event, HotkeyAction, Waker};
use crate::model::{Settings, Source};
use crossbeam_channel::Sender;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Queues an event for the UI thread and wakes it; callable from any thread.
type Notify = Arc<dyn Fn(Event) + Send + Sync>;

pub struct Platform {
    remap: remap::Remapper,
    tray: Option<tray::Tray>,
    /// Mirrors the engine's pause state for the tray menu.
    remap_paused: Arc<AtomicBool>,
}

impl Platform {
    pub fn start(wake: Waker, tx: Sender<Event>) -> Self {
        let capture_wake = wake.clone();
        let notify: Notify = Arc::new(move |ev| {
            if tx.send(ev).is_ok() {
                wake();
            }
        });
        instance::serve(notify.clone());
        x11::init(notify.clone());
        let remap_paused = Arc::new(AtomicBool::new(false));
        let tray = tray::Tray::spawn(notify.clone(), remap_paused.clone());
        Platform { remap: remap::Remapper::new(notify, capture_wake), tray, remap_paused }
    }

    /// Applies hotkeys and remaps; returns human-readable errors.
    pub fn apply(&self, settings: &Settings) -> Vec<String> {
        let hk = &settings.hotkeys;
        let (hotkeys, mut errors) =
            hotkey::parse(&[(HotkeyAction::Clipboard, &hk.clipboard), (HotkeyAction::Snippets, &hk.snippets), (HotkeyAction::NewNote, &hk.new_note)]);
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

pub fn clipboard_is_sensitive() -> bool {
    false
}

/// The app that put the current content on the clipboard, and its window title.
pub fn clipboard_source() -> Source {
    x11::clipboard_source()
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

/// `Some(true)` when the active window belongs to this process; `None` when it is not known
/// (Wayland, or no window active).
pub fn foreground_is_own() -> Option<bool> {
    x11::foreground_is_own()
}

pub fn initial_window_origin(w: i32, h: i32) -> Option<(i32, i32)> {
    x11::initial_window_origin(w, h)
}

pub fn raise_main_window(center: bool) {
    x11::raise_main_window(center);
}
