//! Input devices for the remapper: which keyboards to grab, grabbing them safely, the uinput
//! virtual keyboard that re-emits their keys, and noticing keyboards plugged in later.

use evdev::{AttributeSet, Device, KeyCode, uinput::VirtualDevice};
use std::fs::File;
use std::io::{ErrorKind, Read, Result};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Creates the virtual keyboard that carries the remapped keys.
pub fn virtual_keyboard() -> Result<VirtualDevice> {
    // It has to be able to send every key any keyboard may have (numpad, media keys, ...),
    // including ones plugged in later, or those keys would be lost. The button ranges
    // (0x100..0x160, BTN_DPAD_* at 0x220..0x224 and BTN_TRIGGER_HAPPY from 0x2c0) are left out
    // so the device is not taken for a mouse or a game controller.
    let mut keys = AttributeSet::<KeyCode>::new();
    for code in (1..0x100).chain(0x160..0x220).chain(0x224..0x2c0) {
        keys.insert(KeyCode::new(code));
    }
    VirtualDevice::builder()?.name("velqit virtual keyboard").with_keys(&keys)?.build()
}

/// Whether `dev` (at `/dev/input/eventN`) is a physical keyboard to grab. Virtual devices, our
/// own and those of other remappers, are left alone: grabbing another remapper's output while it
/// grabs ours sends every key round in a loop between the two, which leaves the keyboard dead or
/// repeating a key.
pub fn is_keyboard(path: &Path, dev: &Device) -> bool {
    dev.supported_keys().is_some_and(|k| k.contains(KeyCode::KEY_A) && k.contains(KeyCode::KEY_ENTER)) && !is_virtual(path)
}

/// Whether the device node `/dev/input/eventN` belongs to a virtual (software) input device.
fn is_virtual(path: &Path) -> bool {
    let Some(name) = path.file_name() else { return false };
    std::fs::canonicalize(Path::new("/sys/class/input").join(name)).is_ok_and(|p| p.starts_with("/sys/devices/virtual"))
}

fn any_key_down(dev: &Device) -> Result<bool> {
    Ok(dev.get_key_state()?.iter().next().is_some())
}

/// Grabs `dev` unless one of its keys is down; returns whether it did.
///
/// A key held while the grab starts would stay down for good: the compositor saw its press on
/// the physical keyboard, but its release only reaches us (and a release from the virtual
/// keyboard does not count for the physical one), so it repeats forever (e.g. the Enter that
/// launched velqit from a terminal) or, for a modifier, turns every key into a shortcut.
pub fn try_grab(dev: &mut Device) -> Result<bool> {
    if any_key_down(dev)? {
        return Ok(false);
    }
    // Everything queued so far has already reached the compositor; replaying it after the grab
    // would type it twice.
    drain(dev)?;
    dev.grab()?;
    // A key pressed between the check and the grab: let go and wait for it as well.
    if any_key_down(dev)? {
        dev.ungrab()?;
        return Ok(false);
    }
    Ok(true)
}

/// Retries [`try_grab`] until it succeeds; returns false when stopped first.
pub fn grab_when_idle(dev: &mut Device, stop: &AtomicBool) -> Result<bool> {
    while !try_grab(dev)? {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(true)
}

/// Discards the events waiting on the (non-blocking) device.
fn drain(dev: &mut Device) -> Result<()> {
    loop {
        match dev.fetch_events() {
            // An empty read means nothing is left (and must not spin).
            Ok(events) => {
                if events.count() == 0 {
                    return Ok(());
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

/// Waits for `fd` to become readable, up to `timeout_ms`; false on timeout or error.
pub fn poll_readable(fd: i32, timeout_ms: i32) -> bool {
    let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    // SAFETY: `pfd` is a valid pollfd and the count is 1.
    unsafe { libc::poll(&mut pfd, 1, timeout_ms) > 0 }
}

/// Calls `changed` whenever input devices may have been added, until `stop` is set. `/dev/input`
/// is watched with inotify; a node appears before udev has set its permissions, so a change of
/// attributes counts as well, and `changed` runs a moment after the last event.
pub fn watch(stop: &AtomicBool, mut changed: impl FnMut()) {
    // SAFETY: plain syscall without pointers.
    let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if raw < 0 {
        eprintln!("keyboard hotplug unavailable: {}", std::io::Error::last_os_error());
        return;
    }
    // SAFETY: `raw` was just created by us and is owned (closed once, by the `OwnedFd`).
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: `fd` is an inotify descriptor and the path is a static NUL-terminated string.
    let watch = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c"/dev/input".as_ptr(), libc::IN_CREATE | libc::IN_ATTRIB) };
    if watch < 0 {
        eprintln!("keyboard hotplug unavailable: {}", std::io::Error::last_os_error());
        return;
    }
    let mut events = File::from(fd);
    let mut buf = [0u8; 4096];
    while !stop.load(Ordering::Relaxed) {
        if !poll_readable(events.as_raw_fd(), 200) {
            continue;
        }
        // The event contents do not matter, a rescan finds what changed.
        loop {
            match events.read(&mut buf) {
                Ok(n) if n > 0 => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() != ErrorKind::WouldBlock => {
                    eprintln!("keyboard hotplug stopped: {e}");
                    return;
                }
                _ => break,
            }
        }
        // udev applies group and mode right after the node appears; give it a moment (in short
        // steps, so stopping does not have to wait for all of it).
        for _ in 0..6 {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        changed();
    }
}
