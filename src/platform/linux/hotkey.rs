//! Global hotkeys on Linux. There is no portable way to register one (Wayland has none), so
//! they are matched on the key stream velqit already sees while it grabs the keyboards
//! (`remap.rs`). Matching runs on the output side, after remapping, like `RegisterHotKey`
//! sees remapped keys on Windows. A matched key press is swallowed together with its repeats
//! and release; the modifiers have already gone out and are released normally.

use super::super::HotkeyAction;
use crate::keys::{self, Mods};

/// Evdev codes of the left and right modifier keys.
const CTRL: [u16; 2] = [29, 97];
const SHIFT: [u16; 2] = [42, 54];
const ALT: [u16; 2] = [56, 100];
const META: [u16; 2] = [125, 126];

#[derive(Clone, Debug)]
pub struct Hotkey {
    mods: Mods,
    vk: u16,
    action: HotkeyAction,
}

/// Parses the configured hotkeys; empty ones are skipped, invalid ones reported.
pub fn parse(wanted: &[(HotkeyAction, &str)]) -> (Vec<Hotkey>, Vec<String>) {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for &(action, text) in wanted {
        if text.trim().is_empty() {
            continue;
        }
        match keys::parse_hotkey(text) {
            Ok((mods, vk)) => out.push(Hotkey { mods, vk, action }),
            Err(e) => errors.push(e),
        }
    }
    (out, errors)
}

/// Tracks what has been emitted so far: which keys are down (for the modifier state) and which
/// presses were swallowed as hotkeys (so their repeats and releases are swallowed as well).
pub struct Filter {
    down: Vec<bool>,
    swallowed: Vec<bool>,
}

impl Filter {
    pub fn new(code_count: usize) -> Self {
        Filter { down: vec![false; code_count], swallowed: vec![false; code_count] }
    }

    fn any_down(&self, codes: [u16; 2]) -> bool {
        codes.iter().any(|&c| self.down[c as usize])
    }

    fn mods(&self) -> Mods {
        Mods { ctrl: self.any_down(CTRL), alt: self.any_down(ALT), shift: self.any_down(SHIFT), win: self.any_down(META) }
    }

    /// Passes one outgoing event (evdev code, value) through: returns whether to emit it, and
    /// the hotkey it triggered. `vk` is the event's virtual-key code, if it has one.
    pub fn feed(&mut self, hotkeys: &[Hotkey], code: u16, vk: Option<u16>, value: i32) -> (bool, Option<HotkeyAction>) {
        let c = code as usize;
        if c >= self.down.len() {
            return (true, None);
        }
        match value {
            0 => {
                self.down[c] = false;
                (!std::mem::take(&mut self.swallowed[c]), None)
            }
            1 if !self.down[c] => {
                let mods = self.mods();
                if let Some(h) = vk.and_then(|vk| hotkeys.iter().find(|h| h.vk == vk && h.mods == mods)) {
                    self.swallowed[c] = true;
                    return (false, Some(h.action));
                }
                // A fresh press clears a mark whose release went out under another code (the
                // rules changed while the hotkey was held).
                self.swallowed[c] = false;
                self.down[c] = true;
                (true, None)
            }
            // Repeats, and presses of keys already down.
            _ => (!self.swallowed[c], None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LCTRL: u16 = 29;
    const LALT: u16 = 56;
    const LSHIFT: u16 = 42;
    const KEY_V: u16 = 47;

    fn hotkeys() -> Vec<Hotkey> {
        let (h, errors) = parse(&[(HotkeyAction::Clipboard, "Ctrl+Alt+V"), (HotkeyAction::Snippets, ""), (HotkeyAction::NewNote, "V")]);
        assert_eq!(h.len(), 1);
        assert_eq!(errors.len(), 1);
        h
    }

    #[test]
    fn matches_exact_modifiers_and_swallows_the_key() {
        let h = hotkeys();
        let mut f = Filter::new(768);
        assert_eq!(f.feed(&h, LCTRL, Some(0xA2), 1), (true, None));
        assert_eq!(f.feed(&h, LALT, Some(0xA4), 1), (true, None));
        assert_eq!(f.feed(&h, KEY_V, Some(0x56), 1), (false, Some(HotkeyAction::Clipboard)));
        assert_eq!(f.feed(&h, KEY_V, Some(0x56), 2), (false, None));
        assert_eq!(f.feed(&h, KEY_V, Some(0x56), 0), (false, None));
        // The modifiers themselves go out normally.
        assert_eq!(f.feed(&h, LALT, Some(0xA4), 0), (true, None));
        assert_eq!(f.feed(&h, LCTRL, Some(0xA2), 0), (true, None));
        // Plain V afterwards is not swallowed.
        assert_eq!(f.feed(&h, KEY_V, Some(0x56), 1), (true, None));
        assert_eq!(f.feed(&h, KEY_V, Some(0x56), 0), (true, None));
    }

    #[test]
    fn extra_modifier_does_not_match() {
        let h = hotkeys();
        let mut f = Filter::new(768);
        for code in [LCTRL, LALT, LSHIFT] {
            f.feed(&h, code, None, 1);
        }
        assert_eq!(f.feed(&h, KEY_V, Some(0x56), 1), (true, None));
    }

    #[test]
    fn stale_swallow_mark_is_cleared_by_a_plain_press() {
        let h = hotkeys();
        let mut f = Filter::new(768);
        f.feed(&h, LCTRL, None, 1);
        f.feed(&h, LALT, None, 1);
        assert_eq!(f.feed(&h, KEY_V, Some(0x56), 1), (false, Some(HotkeyAction::Clipboard)));
        // Its release never arrives as KEY_V; the modifiers go up.
        f.feed(&h, LALT, None, 0);
        f.feed(&h, LCTRL, None, 0);
        assert_eq!(f.feed(&h, KEY_V, Some(0x56), 1), (true, None));
        assert_eq!(f.feed(&h, KEY_V, Some(0x56), 2), (true, None));
        assert_eq!(f.feed(&h, KEY_V, Some(0x56), 0), (true, None));
    }
}
