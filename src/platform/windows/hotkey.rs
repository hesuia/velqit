//! Global hotkeys (`RegisterHotKey`), registered on the platform thread.

use super::HotkeyAction;
use crate::keys;
use std::sync::Mutex;
use std::sync::mpsc::Sender;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// The hotkeys that should be registered. Every apply request re-registers the latest set, so a
/// request handled late (after its caller stopped waiting) cannot leave an older or empty set.
pub(super) static WANTED_HOTKEYS: Mutex<Vec<(HotkeyAction, String)>> = Mutex::new(Vec::new());
/// Where the waiting caller wants the errors of the next registration.
pub(super) static HOTKEY_REPLY: Mutex<Option<Sender<Vec<String>>>> = Mutex::new(None);

/// Re-registers the wanted hotkeys for the calling thread (the platform thread) and replies with
/// the errors.
pub(super) fn register_hotkeys(registered: &mut Vec<i32>) {
    for id in registered.drain(..) {
        // SAFETY: thread hotkey (no window) registered earlier by this thread.
        let _ = unsafe { UnregisterHotKey(None, id) };
    }
    let mut errors = Vec::new();
    let wanted = super::hook::lock(&WANTED_HOTKEYS).clone();
    for (action, text) in wanted {
        if text.trim().is_empty() {
            continue;
        }
        let (m, vk) = match keys::parse_hotkey(&text) {
            Ok(v) => v,
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        let mut mods = MOD_NOREPEAT;
        if m.ctrl {
            mods |= MOD_CONTROL;
        }
        if m.alt {
            mods |= MOD_ALT;
        }
        if m.shift {
            mods |= MOD_SHIFT;
        }
        if m.win {
            mods |= MOD_WIN;
        }
        let id = action as i32 + 1;
        // SAFETY: plain call without pointers; the hotkey belongs to this thread's queue.
        if unsafe { RegisterHotKey(None, id, mods, vk as u32) }.is_ok() {
            registered.push(id);
        } else {
            errors.push(format!("ホットキー '{text}' を登録できません (他のアプリが使用中の可能性)"));
        }
    }
    if let Some(tx) = super::hook::lock(&HOTKEY_REPLY).take() {
        let _ = tx.send(errors);
    }
}
