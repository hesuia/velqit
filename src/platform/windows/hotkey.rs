//! Global hotkeys (`RegisterHotKey`). Hotkeys belong to the thread that registers them, so the
//! platform thread registers them when asked (`WM_APPLY_HOTKEYS`) and replies with the errors.

use crate::platform::HotkeyAction;
use crate::platform::common::Hotkey;
use crossbeam_channel::Sender;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// A set of hotkeys to register in place of the current ones, and where its errors go.
pub(super) struct Request {
    pub hotkeys: Vec<Hotkey>,
    pub reply: Sender<Vec<String>>,
}

/// The `RegisterHotKey` id of an action (ids start at 1).
fn id(action: HotkeyAction) -> i32 {
    HotkeyAction::ALL.iter().position(|&a| a == action).map_or(0, |i| i as i32 + 1)
}

/// The action of a `WM_HOTKEY` id.
pub(super) fn action(id: usize) -> Option<HotkeyAction> {
    HotkeyAction::ALL.get(id.checked_sub(1)?).copied()
}

/// The thread's registered hotkeys.
#[derive(Default)]
pub(super) struct Registered(Vec<i32>);

impl Registered {
    /// Replaces the registered hotkeys with `hotkeys` (on the calling thread); returns the errors.
    pub fn replace(&mut self, hotkeys: &[Hotkey]) -> Vec<String> {
        for id in self.0.drain(..) {
            // SAFETY: thread hotkey (no window) registered earlier by this thread.
            let _ = unsafe { UnregisterHotKey(None, id) };
        }
        let mut errors = Vec::new();
        for h in hotkeys {
            let mut mods = MOD_NOREPEAT;
            for (on, flag) in [(h.mods.ctrl, MOD_CONTROL), (h.mods.alt, MOD_ALT), (h.mods.shift, MOD_SHIFT), (h.mods.win, MOD_WIN)] {
                if on {
                    mods |= flag;
                }
            }
            let id = id(h.action);
            // SAFETY: plain call without pointers; the hotkey belongs to this thread's queue.
            if unsafe { RegisterHotKey(None, id, mods, h.vk as u32) }.is_ok() {
                self.0.push(id);
            } else {
                errors.push(format!("ホットキー '{}' を登録できません (他のアプリが使用中の可能性)", h.text));
            }
        }
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        for a in HotkeyAction::ALL {
            assert_eq!(action(id(a) as usize), Some(a));
        }
        assert_eq!(action(0), None);
        assert_eq!(action(HotkeyAction::ALL.len() + 1), None);
    }
}
