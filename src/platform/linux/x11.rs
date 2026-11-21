//! X11 window integration through EWMH, for the parts a hidden tray app needs: which window was
//! active before ours (paste target), whether ours is active (`hide_on_blur`), raising and
//! centering the main window, pasting with XTest, and the app behind the clipboard.
//!
//! Active only in an X11 session. Under Wayland (including XWayland, where only X11 clients
//! are visible and velqit itself is not one) everything here is a no-op, see [`use_x11`].
//! `x11rb` speaks the protocol in pure Rust, so nothing has to be installed.

use super::Notify;
use crate::model::Source;
use crate::platform::Event;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::Event as XEvent;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt as _, EventMask, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, Window,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

mod atoms {
    #![allow(non_snake_case)]
    x11rb::atom_manager! {
        pub Atoms: AtomsCookie {
            _NET_ACTIVE_WINDOW,
            _NET_CLIENT_LIST,
            _NET_CURRENT_DESKTOP,
            _NET_MOVERESIZE_WINDOW,
            _NET_WM_NAME,
            _NET_WM_PID,
            _NET_WORKAREA,
            CLIPBOARD,
            UTF8_STRING,
        }
    }
}

/// Keysyms of the keys pressed to paste.
const XK_CONTROL_L: u32 = 0xFFE3;
const XK_V: u32 = 0x76;
const XK_LEFT: u32 = 0xFF51;

/// "Source indication" of EWMH client messages: 2 = pager. Window managers apply their focus
/// stealing prevention to ordinary applications (1) but not to pagers, and a hotkey press is
/// a user action that should always get the window up.
const SOURCE_PAGER: u32 = 2;

/// The main window's title (`ui/main.slint`), used to find it among our windows.
const MAIN_TITLE: &str = "velqit";

static X11: OnceLock<Arc<X11>> = OnceLock::new();

fn get() -> Option<&'static Arc<X11>> {
    X11.get()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether winit will open an X11 window, decided like winit does: `WINIT_UNIX_BACKEND` wins,
/// otherwise Wayland is preferred when a Wayland display is set.
fn use_x11(backend: Option<&str>, wayland_display: Option<&str>, display: Option<&str>) -> bool {
    let set = |v: Option<&str>| v.is_some_and(|v| !v.is_empty());
    match backend {
        Some("wayland") => false,
        Some("x11") => set(display),
        _ => !set(wayland_display) && set(display),
    }
}

/// Connects (in an X11 session) and starts reporting foreground changes through `notify`.
pub fn init(notify: Notify) {
    let var = |k| std::env::var(k).ok();
    if !use_x11(var("WINIT_UNIX_BACKEND").as_deref(), var("WAYLAND_DISPLAY").as_deref(), var("DISPLAY").as_deref()) {
        return;
    }
    let x11 = match X11::connect() {
        Ok(x) => Arc::new(x),
        Err(e) => {
            eprintln!("X11 integration unavailable: {e}");
            return;
        }
    };
    if X11.set(x11.clone()).is_ok() {
        x11.track(notify);
    }
}

struct X11 {
    conn: RustConnection,
    root: Window,
    atoms: atoms::Atoms,
    own_pid: u32,
    /// Whether the XTest extension (fake key events) is there.
    xtest: bool,
    /// Whether XFixes reports clipboard owner changes to the tracker.
    clipboard_events: AtomicBool,
    /// The last active window that was not ours: where a paste goes.
    prev: Mutex<Option<Window>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl X11 {
    fn connect() -> Result<X11, Box<dyn std::error::Error>> {
        let (conn, screen) = RustConnection::connect(None)?;
        let root = conn.setup().roots.get(screen).ok_or("no screen")?.root;
        let atoms = atoms::Atoms::new(&conn)?.reply()?;
        let xtest = conn.xtest_get_version(2, 2).ok().and_then(|c| c.reply().ok()).is_some();
        Ok(X11 { conn, root, atoms, own_pid: std::process::id(), xtest, clipboard_events: AtomicBool::new(false), prev: Mutex::new(None) })
    }

    /// Follows `_NET_ACTIVE_WINDOW` on a thread of its own.
    fn track(self: Arc<Self>, notify: Notify) {
        let mask = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        // The cookie borrows the connection, so only its outcome is kept.
        let selected = self.conn.change_window_attributes(self.root, &mask).is_ok();
        if !selected || self.conn.flush().is_err() {
            return;
        }
        // A new clipboard owner means new content: wake the clipboard watcher at once instead of
        // having it poll. The request is checked, as XFixes may be missing.
        let xfixes = self.conn.xfixes_query_version(5, 0).ok().and_then(|c| c.reply().ok()).is_some();
        let events = xfixes
            && self
                .conn
                .xfixes_select_selection_input(self.root, self.atoms.CLIPBOARD, SelectionEventMask::SET_SELECTION_OWNER)
                .is_ok_and(|c| c.check().is_ok());
        self.clipboard_events.store(events, Ordering::Relaxed);
        if let Some(w) = self.active().filter(|&w| !self.is_own(w)) {
            *lock(&self.prev) = Some(w);
        }
        let _ = std::thread::Builder::new().name("velqit-x11".into()).spawn(move || {
            while let Ok(event) = self.conn.wait_for_event() {
                let e = match event {
                    XEvent::PropertyNotify(e) => e,
                    XEvent::XfixesSelectionNotify(e) if e.selection == self.atoms.CLIPBOARD => {
                        crate::clipboard::notify();
                        continue;
                    }
                    _ => continue,
                };
                if e.atom != self.atoms._NET_ACTIVE_WINDOW {
                    continue;
                }
                // None while no window is active; the Windows backend ignores that as well.
                let Some(w) = self.active() else { continue };
                let own = self.is_own(w);
                if !own {
                    *lock(&self.prev) = Some(w);
                }
                notify(Event::ForegroundChanged { own });
            }
            eprintln!("X11 connection lost; foreground tracking stopped");
        });
    }

    /// A property as 32-bit values; empty when it is missing or of another type.
    fn cardinals(&self, win: Window, property: Atom, ty: AtomEnum) -> Vec<u32> {
        let reply = self.conn.get_property(false, win, property, ty, 0, 4096).ok().and_then(|c| c.reply().ok());
        reply.and_then(|r| r.value32().map(Iterator::collect)).unwrap_or_default()
    }

    fn active(&self) -> Option<Window> {
        self.cardinals(self.root, self.atoms._NET_ACTIVE_WINDOW, AtomEnum::WINDOW).first().copied().filter(|&w| w != 0)
    }

    fn pid(&self, win: Window) -> Option<u32> {
        self.cardinals(win, self.atoms._NET_WM_PID, AtomEnum::CARDINAL).first().copied()
    }

    fn is_own(&self, win: Window) -> bool {
        self.pid(win) == Some(self.own_pid)
    }

    /// A text property of up to 64 KiB (`RESOURCE_MANAGER` can be large).
    fn text(&self, win: Window, property: Atom, ty: impl Into<Atom>) -> Option<String> {
        let reply = self.conn.get_property(false, win, property, ty, 0, 16384).ok()?.reply().ok()?;
        (reply.format == 8 && !reply.value.is_empty()).then(|| String::from_utf8_lossy(&reply.value).into_owned())
    }

    fn title(&self, win: Window) -> String {
        let title = self.text(win, self.atoms._NET_WM_NAME, self.atoms.UTF8_STRING).or_else(|| self.text(win, AtomEnum::WM_NAME.into(), AtomEnum::STRING));
        title.unwrap_or_default().trim().chars().take(200).collect()
    }

    /// Asks the window manager (through the root window, as EWMH defines it) to act on `win`.
    fn send_to_root(&self, win: Window, message: Atom, data: [u32; 5]) {
        let event = ClientMessageEvent::new(32, win, message, data);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        let _ = self.conn.send_event(false, self.root, mask, event);
        let _ = self.conn.flush();
    }

    fn activate(&self, win: Window) {
        self.send_to_root(win, self.atoms._NET_ACTIVE_WINDOW, [SOURCE_PAGER, 0, 0, 0, 0]);
    }

    /// Our main window: a client of ours titled "velqit".
    fn main_window(&self) -> Option<Window> {
        let clients = self.cardinals(self.root, self.atoms._NET_CLIENT_LIST, AtomEnum::WINDOW);
        clients.into_iter().find(|&w| self.is_own(w) && self.title(w) == MAIN_TITLE)
    }

    /// The primary monitor (RandR), else the first one.
    fn monitor(&self) -> Option<Rect> {
        let monitors = self.conn.randr_get_monitors(self.root, true).ok()?.reply().ok()?.monitors;
        let m = monitors.iter().find(|m| m.primary).or(monitors.first())?;
        Some(Rect { x: m.x.into(), y: m.y.into(), w: m.width.into(), h: m.height.into() })
    }

    /// The work area (screen minus panels) of the current desktop. For several monitors the
    /// window manager reports the bounding box of all of them.
    fn work_area(&self) -> Option<Rect> {
        let desktop = self.cardinals(self.root, self.atoms._NET_CURRENT_DESKTOP, AtomEnum::CARDINAL).first().copied().unwrap_or(0) as usize;
        let all = self.cardinals(self.root, self.atoms._NET_WORKAREA, AtomEnum::CARDINAL);
        let &[x, y, w, h] = all.get(desktop * 4..desktop * 4 + 4)? else { return None };
        Some(Rect { x: x as i32, y: y as i32, w: w as i32, h: h as i32 })
    }

    /// Where windows are centered: the primary monitor without the panels.
    fn screen_area(&self) -> Option<Rect> {
        match (self.monitor(), self.work_area()) {
            (Some(m), Some(w)) => Some(intersect(m, w).unwrap_or(m)),
            (m, w) => m.or(w),
        }
    }

    /// Display scale from `Xft.dpi`, which is what winit uses without a desktop-wide setting.
    fn scale(&self) -> f64 {
        let resources = self.text(self.root, AtomEnum::RESOURCE_MANAGER.into(), AtomEnum::STRING);
        resources.as_deref().and_then(parse_xft_dpi).filter(|&d| d > 0.0).map_or(1.0, |d| d / 96.0)
    }

    /// X keycodes of the keysyms, in the current keyboard layout.
    fn keycodes<const N: usize>(&self, syms: [u32; N]) -> Option<[u8; N]> {
        let setup = self.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let map = self.conn.get_keyboard_mapping(min, max - min + 1).ok()?.reply().ok()?;
        let mut codes = [0; N];
        for (code, sym) in codes.iter_mut().zip(syms) {
            *code = find_keycode(min, map.keysyms_per_keycode.into(), &map.keysyms, sym)?;
        }
        Some(codes)
    }

    fn fake_key(&self, keycode: u8, press: bool) {
        let kind = if press { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT };
        let _ = self.conn.xtest_fake_input(kind, keycode, 0, self.root, 0, 0, 0);
    }

    fn tap(&self, keycodes: &[u8], modifier: Option<u8>) {
        if let Some(m) = modifier {
            self.fake_key(m, true);
        }
        for &k in keycodes {
            self.fake_key(k, true);
            self.fake_key(k, false);
        }
        if let Some(m) = modifier {
            self.fake_key(m, false);
        }
        let _ = self.conn.flush();
    }
}

/// Whether the X11 integration is running, for the paste path to fall back on nothing.
fn can_paste() -> Option<&'static Arc<X11>> {
    get().filter(|x| x.xtest)
}

/// Switches to the window that was active before ours, then sends Ctrl+V (and `cursor_back`
/// times Left, to put the caret back inside pasted text such as snippet placeholders).
pub fn paste(cursor_back: usize) {
    let Some(x) = can_paste().cloned() else { return };
    let _ = std::thread::Builder::new().name("velqit-paste".into()).spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        let prev = *lock(&x.prev);
        if let Some(prev) = prev {
            x.activate(prev);
            // Wait until the window manager has moved the focus (up to ~0.6 s), then let the
            // application settle.
            for _ in 0..30 {
                if x.active() == Some(prev) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Never paste into ourselves: the target may have been closed, or the focus not moved.
        if x.active().is_some_and(|w| x.is_own(w)) {
            return;
        }
        let Some([ctrl, v, left]) = x.keycodes([XK_CONTROL_L, XK_V, XK_LEFT]) else { return };
        x.tap(&[v], Some(ctrl));
        if cursor_back > 0 {
            // Let the target finish pasting before the caret moves.
            std::thread::sleep(Duration::from_millis(120));
            x.tap(&vec![left; cursor_back], None);
        }
    });
}

/// Whether clipboard changes are reported (so the watcher does not have to poll quickly).
pub fn clipboard_events() -> bool {
    get().is_some_and(|x| x.clipboard_events.load(Ordering::Relaxed))
}

pub fn foreground_is_own() -> Option<bool> {
    let x = get()?;
    x.active().map(|w| x.is_own(w))
}

/// Top-left that centers a `w` x `h` window (logical pixels) on the screen, before it exists.
pub fn initial_window_origin(w: i32, h: i32) -> Option<(i32, i32)> {
    let x = get()?;
    let scale = x.scale();
    Some(centered(x.screen_area()?, (w as f64 * scale) as i32, (h as f64 * scale) as i32))
}

/// Raises the main window and asks for the focus; with `center`, first moves it to the middle
/// of the screen. Does nothing while the window does not exist yet.
pub fn raise_main_window(center: bool) {
    let Some(x) = get() else { return };
    let Some(win) = x.main_window() else { return };
    if center
        && let Some(area) = x.screen_area()
        && let Some(geo) = x.conn.get_geometry(win).ok().and_then(|c| c.reply().ok())
    {
        let (px, py) = centered(area, geo.width.into(), geo.height.into());
        // Flags: x and y are valid (bits 8 and 9), source indication pager (bits 12-15).
        let flags = 0x100 | 0x200 | (SOURCE_PAGER << 12);
        x.send_to_root(win, x.atoms._NET_MOVERESIZE_WINDOW, [flags, px as u32, py as u32, 0, 0]);
    }
    x.activate(win);
}

/// The app that owns the clipboard and its window title. The owner is usually a hidden window
/// without a title, so the title comes from the active window when it belongs to the same
/// process; without an owner the active window is used.
pub fn clipboard_source() -> Source {
    let Some(x) = get() else { return Source::default() };
    let active = x.active();
    let owner = x.conn.get_selection_owner(x.atoms.CLIPBOARD).ok().and_then(|c| c.reply().ok()).map(|r| r.owner).filter(|&w| w != 0);
    let active_pid = active.and_then(|w| x.pid(w));
    let Some(pid) = owner.and_then(|w| x.pid(w)).or(active_pid) else { return Source::default() };
    let title = match active {
        Some(w) if active_pid == Some(pid) => x.title(w),
        _ => String::new(),
    };
    Source { app: exe_name(pid).unwrap_or_default(), title }
}

/// Lower-case executable name of a process.
fn exe_name(pid: u32) -> Option<String> {
    let from_exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    let name = from_exe.or_else(|| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok())?;
    let name = name.trim().trim_end_matches(" (deleted)").to_lowercase();
    (!name.is_empty()).then_some(name)
}

fn parse_xft_dpi(resources: &str) -> Option<f64> {
    resources.lines().find_map(|l| l.strip_prefix("Xft.dpi:")?.trim().parse().ok())
}

/// The first keycode that produces `sym` unshifted or shifted, else on any level or group.
fn find_keycode(min: u8, per_keycode: usize, keysyms: &[u32], sym: u32) -> Option<u8> {
    if per_keycode == 0 {
        return None;
    }
    let position = |columns: usize| keysyms.chunks(per_keycode).position(|row| row.iter().take(columns).any(|&k| k == sym));
    let index = position(2).or_else(|| position(per_keycode))?;
    min.checked_add(u8::try_from(index).ok()?)
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (r, bottom) = ((a.x + a.w).min(b.x + b.w), (a.y + a.h).min(b.y + b.h));
    (r > x && bottom > y).then_some(Rect { x, y, w: r - x, h: bottom - y })
}

fn centered(area: Rect, w: i32, h: i32) -> (i32, i32) {
    (area.x + (area.w - w) / 2, area.y + (area.h - h) / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_choice_follows_winit() {
        assert!(use_x11(None, None, Some(":0")));
        assert!(!use_x11(None, Some("wayland-0"), Some(":0")));
        assert!(use_x11(None, Some(""), Some(":0")));
        assert!(!use_x11(None, None, None));
        assert!(use_x11(Some("x11"), Some("wayland-0"), Some(":0")));
        assert!(!use_x11(Some("x11"), None, None));
        assert!(!use_x11(Some("wayland"), None, Some(":0")));
    }

    #[test]
    fn keycode_lookup() {
        // Two keycodes (min 8) with two columns: a/A and v/V; a third that only has v on level 3.
        let keysyms = [0x61, 0x41, 0x76, 0x56, 0, 0];
        assert_eq!(find_keycode(8, 2, &keysyms, 0x76), Some(9));
        assert_eq!(find_keycode(8, 2, &keysyms, 0x41), Some(8));
        assert_eq!(find_keycode(8, 2, &keysyms, 0x7A), None);
        let keysyms = [0x61, 0x41, 0, 0, 0x7A, 0x5A, 0x76, 0, 0, 0, 0, 0];
        assert_eq!(find_keycode(10, 6, &keysyms, 0x76), Some(11));
        assert_eq!(find_keycode(10, 0, &keysyms, 0x76), None);
    }

    #[test]
    fn areas() {
        let monitor = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        // A 28 px panel at the bottom of a two-monitor desktop.
        let work = Rect { x: 0, y: 0, w: 3840, h: 1052 };
        let area = intersect(monitor, work).unwrap();
        assert_eq!(area, Rect { x: 0, y: 0, w: 1920, h: 1052 });
        assert_eq!(centered(area, 900, 540), (510, 256));
        assert_eq!(intersect(monitor, Rect { x: 2000, y: 0, w: 100, h: 100 }), None);
    }

    #[test]
    fn xft_dpi() {
        assert_eq!(parse_xft_dpi("Xft.antialias:\t1\nXft.dpi:\t144\n"), Some(144.0));
        assert_eq!(parse_xft_dpi("Xft.antialias:\t1\n"), None);
    }
}
