//! Pieces shared by the native backends, so both behave (and read) the same: event delivery,
//! hotkey parsing, the tray menu, capture results and window geometry.

use super::{Event, HotkeyAction, Waker};
use crate::keys::{self, Mods};
use crate::model::Hotkeys;
use crate::remap::Capture;
use crossbeam_channel::Sender;
use std::sync::{Mutex, MutexGuard};

/// Locks, ignoring poisoning: a panic must never escape a hook or a worker (on Windows it would
/// abort the process), and the guarded state stays usable.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Queues events for the UI thread and wakes it; cheap to clone, usable from any thread.
#[derive(Clone)]
pub struct Notifier {
    tx: Sender<Event>,
    wake: Waker,
}

impl Notifier {
    pub fn new(tx: Sender<Event>, wake: Waker) -> Self {
        Notifier { tx, wake }
    }

    pub fn send(&self, ev: Event) {
        if self.tx.send(ev).is_ok() {
            (self.wake)();
        }
    }

    /// Wakes the UI thread without an event, for state it polls (the key capture).
    pub fn wake(&self) {
        (self.wake)();
    }
}

/// A configured global hotkey.
#[derive(Clone, Debug, PartialEq)]
pub struct Hotkey {
    pub action: HotkeyAction,
    pub mods: Mods,
    pub vk: u16,
    /// As configured, for error messages.
    pub text: String,
}

/// Parses the configured hotkeys; empty ones are skipped, invalid ones reported.
pub fn parse_hotkeys(hk: &Hotkeys) -> (Vec<Hotkey>, Vec<String>) {
    parse_hotkey_list(&HotkeyAction::ALL.map(|a| (a, a.configured(hk))))
}

fn parse_hotkey_list(wanted: &[(HotkeyAction, &str)]) -> (Vec<Hotkey>, Vec<String>) {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for &(action, text) in wanted {
        if text.trim().is_empty() {
            continue;
        }
        match keys::parse_hotkey(text) {
            Ok((mods, vk)) => out.push(Hotkey { action, mods, vk, text: text.trim().to_string() }),
            Err(e) => errors.push(e),
        }
    }
    (out, errors)
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 3] = [HotkeyAction::Clipboard, HotkeyAction::Snippets, HotkeyAction::NewNote];

    /// The hotkey text the settings assign to this action.
    fn configured(self, hk: &Hotkeys) -> &str {
        match self {
            HotkeyAction::Clipboard => &hk.clipboard,
            HotkeyAction::Snippets => &hk.snippets,
            HotkeyAction::NewNote => &hk.new_note,
        }
    }
}

/// One entry of the tray menu.
pub enum TrayItem {
    Separator,
    /// `checked` is `Some` for a check item.
    Entry {
        label: &'static str,
        checked: Option<bool>,
        event: Event,
    },
}

/// The tray menu, defined once so every backend shows the same one.
pub fn tray_menu(remap_paused: bool) -> [TrayItem; 6] {
    use TrayItem::{Entry, Separator};
    [
        Entry { label: "開く", checked: None, event: Event::TrayOpen },
        Separator,
        Entry { label: "キーリマップを一時停止", checked: Some(remap_paused), event: Event::TrayToggleRemap },
        Entry { label: "クリップボード履歴を一時停止", checked: Some(crate::clipboard::is_paused()), event: Event::TrayToggleClip },
        Separator,
        Entry { label: "終了", checked: None, event: Event::TrayQuit },
    ]
}

/// Takes the recorded keys out of `capture` once every captured key has been released.
pub fn take_finished(capture: &mut Option<Capture>) -> Option<Vec<u16>> {
    if capture.as_ref().is_some_and(|c| c.done) { capture.take().map(|c| c.keys) } else { None }
}

/// The main window's title (`ui/main.slint`), used to find it among our windows.
pub const MAIN_WINDOW_TITLE: &str = "velqit";

/// A window title as stored with clipboard items: trimmed and at most 200 characters.
pub fn clean_title(title: &str) -> String {
    title.trim().chars().take(200).collect()
}

/// A screen rectangle in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// The overlap of two rectangles, if any.
    #[cfg_attr(windows, allow(dead_code))] // only X11 needs it
    pub fn intersect(self, b: Rect) -> Option<Rect> {
        let (x, y) = (self.x.max(b.x), self.y.max(b.y));
        let (right, bottom) = ((self.x + self.w).min(b.x + b.w), (self.y + self.h).min(b.y + b.h));
        (right > x && bottom > y).then_some(Rect { x, y, w: right - x, h: bottom - y })
    }

    /// Top-left position that centers a `w` x `h` window in this rectangle.
    pub fn centered(self, w: i32, h: i32) -> (i32, i32) {
        (self.x + (self.w - w) / 2, self.y + (self.h - h) / 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_skip_empty_and_report_invalid() {
        let (h, errors) = parse_hotkey_list(&[(HotkeyAction::Clipboard, "Ctrl+Alt+V"), (HotkeyAction::Snippets, " "), (HotkeyAction::NewNote, "V")]);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].action, HotkeyAction::Clipboard);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn every_action_reads_its_own_setting() {
        let hk = Hotkeys { clipboard: "Ctrl+Alt+V".into(), snippets: "Ctrl+Alt+S".into(), new_note: "Ctrl+Alt+N".into() };
        let (h, errors) = parse_hotkeys(&hk);
        assert!(errors.is_empty());
        let actions: Vec<_> = h.iter().map(|h| h.action).collect();
        assert_eq!(actions, HotkeyAction::ALL);
        assert_ne!(h[0].vk, h[1].vk);
        assert_ne!(h[1].vk, h[2].vk);
    }

    #[test]
    fn capture_is_taken_only_when_done() {
        let mut slot = Some(Capture::default());
        assert_eq!(take_finished(&mut slot), None);
        assert!(slot.is_some());
        slot.as_mut().unwrap().done = true;
        assert_eq!(take_finished(&mut slot), Some(Vec::new()));
        assert!(slot.is_none());
    }

    #[test]
    fn areas() {
        let monitor = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        // A 28 px panel at the bottom of a two-monitor desktop.
        let work = Rect { x: 0, y: 0, w: 3840, h: 1052 };
        let area = monitor.intersect(work).unwrap();
        assert_eq!(area, Rect { x: 0, y: 0, w: 1920, h: 1052 });
        assert_eq!(area.centered(900, 540), (510, 256));
        assert_eq!(monitor.intersect(Rect { x: 2000, y: 0, w: 100, h: 100 }), None);
    }
}
