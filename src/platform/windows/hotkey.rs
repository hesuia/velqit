//! Global hotkeys (`RegisterHotKey`), registered on the platform thread.

use super::HotkeyAction;
use crate::keys;
use std::sync::Mutex;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// Hotkeys waiting to be (re)registered by the platform thread, and the resulting errors.
pub(super) static PENDING_HOTKEYS: Mutex<Vec<(HotkeyAction, String)>> = Mutex::new(Vec::new());
pub(super) static HOTKEY_ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(super) unsafe fn register_hotkeys(registered: &mut Vec<i32>) {
    unsafe {
        for id in registered.drain(..) {
            let _ = UnregisterHotKey(None, id);
        }
        // Lock errors before draining `pending`: `apply` waits for `pending` to be empty and then
        // reads errors, which must block until we're done.
        let mut errors = HOTKEY_ERRORS.lock().unwrap();
        let pending = std::mem::take(&mut *PENDING_HOTKEYS.lock().unwrap());
        for (action, text) in pending {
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
            if RegisterHotKey(None, id, mods, vk as u32).is_ok() {
                registered.push(id);
            } else {
                errors.push(format!("ホットキー '{text}' を登録できません (他のアプリが使用中の可能性)"));
            }
        }
    }
}
