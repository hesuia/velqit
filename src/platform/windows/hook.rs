//! Low-level keyboard hook, key injection and key-combination capture.

use super::EVENTS;
use crate::keys;
use crate::remap::{Action, Engine};
use std::sync::Mutex;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Marks input we inject so our own hook lets it through. Remap outputs count as keys the
/// user is holding; temporary modifier adjustments (and pastes) don't.
pub(super) const TAG_OUT: usize = 0x5645_4C51; // "VELQ"
pub(super) const TAG_TEMP: usize = 0x5645_4C52;

pub(super) static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);
pub(super) static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);

/// Records a key combination for the remap editor. Keys are swallowed while recording.
#[derive(Default)]
pub(super) struct Capture {
    pub(super) keys: Vec<u16>,
    held: Vec<u16>,
    pub(super) done: bool,
}

impl Capture {
    fn feed(&mut self, vk: u16, down: bool) {
        if self.done {
            return;
        }
        if down {
            if !self.held.contains(&vk) {
                self.held.push(vk);
                self.keys.retain(|&k| k != vk);
                self.keys.push(vk);
            }
        } else {
            self.held.retain(|&k| k != vk);
            // Ignore releases of keys that were already down when recording started.
            self.done = self.held.is_empty() && !self.keys.is_empty();
        }
    }
}

pub(super) fn send(actions: &[Action]) {
    if actions.is_empty() {
        return;
    }
    let inputs: Vec<INPUT> = actions
        .iter()
        .map(|&a| match a {
            Action::Out(vk, down) => key_input(vk, down, TAG_OUT),
            Action::Temp(vk, down) => key_input(vk, down, TAG_TEMP),
        })
        .collect();
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

fn key_input(vk: u16, down: bool, tag: usize) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    if keys::is_extended(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: tag,
            },
        },
    }
}

pub(super) unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let vk = (info.vkCode & 0xFF) as u16;
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            // The lock is released before injecting: SendInput may re-enter this hook.
            let actions = match info.dwExtraInfo {
                TAG_TEMP => None,
                TAG_OUT => {
                    if let Some(e) = ENGINE.lock().unwrap().as_mut() {
                        e.observe(vk, down);
                    }
                    None
                }
                _ => {
                    if let Some(cap) = CAPTURE.lock().unwrap().as_mut() {
                        cap.feed(vk, down);
                        if let Some((_, wake)) = EVENTS.get() {
                            wake();
                        }
                        return LRESULT(1);
                    }
                    ENGINE.lock().unwrap().as_mut().and_then(|e| e.handle(vk, down))
                }
            };
            if let Some(actions) = actions {
                send(&actions);
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}
