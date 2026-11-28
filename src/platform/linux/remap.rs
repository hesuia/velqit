//! Key remapping on Linux: physical keyboards are grabbed through evdev and every event is
//! re-emitted through a uinput virtual keyboard after passing through the shared
//! [`Engine`]. This works on X11, Wayland and the console alike, but needs read access to
//! `/dev/input/event*` and write access to `/dev/uinput` (e.g. membership of the `input`
//! group or a udev rule).
//!
//! Key codes in the engine are Windows virtual-key codes; [`keymap`](super::keymap) translates
//! them to evdev codes.

use super::hotkey::Filter;
use super::keymap::{CODE_COUNT, to_code, to_vk};
use crate::model::RemapRule;
use crate::platform::common::{Hotkey, Notifier, lock, take_finished};
use crate::platform::{Event, HotkeyAction};
use crate::remap::{Action, Capture, Engine};
use evdev::{AttributeSet, Device, EventType, InputEvent, KeyCode, uinput::VirtualDevice};
use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

const VIRTUAL_NAME: &str = "velqit virtual keyboard";

/// Events to emit on the virtual keyboard, as (evdev code, value) with value 0 = release,
/// 1 = press, 2 = auto-repeat.
type Emit = Vec<(u16, i32)>;

/// Runs one physical key event through the engine. Keys without a mapping in [`PAIRS`]
/// pass through untouched. `held` tracks the outputs currently down so repeats can be
/// told apart from fresh presses.
fn process(engine: &mut Engine, held: &mut [bool; CODE_COUNT], code: u16, value: i32) -> Emit {
    let Some(vk) = to_vk(code) else {
        return vec![(code, value)];
    };
    let Some(actions) = engine.handle(vk, value != 0) else {
        return vec![(code, value)];
    };
    let mut out = Vec::new();
    for action in actions {
        match action {
            Action::Out(vk, down) => {
                // The engine wants to hear about its own outputs; there is no hook echo here.
                engine.observe(vk, down);
                if let Some(c) = to_code(vk) {
                    let v = match (down, held[c as usize]) {
                        (true, true) => 2,
                        (true, false) => 1,
                        (false, _) => 0,
                    };
                    held[c as usize] = down;
                    out.push((c, v));
                }
            }
            // Modifier tweaks for Windows quirks; harmless but not needed to track here.
            Action::Temp(vk, down) => {
                if let Some(c) = to_code(vk) {
                    out.push((c, down as i32));
                }
            }
        }
    }
    out
}

/// The virtual keyboard plus the state of the outputs we hold on it.
struct Output {
    dev: VirtualDevice,
    held: [bool; CODE_COUNT],
    /// Everything emitted passes through here, which catches and swallows the hotkeys.
    filter: Filter,
}

impl Output {
    /// Emits `events`, minus the hotkeys among them, which are returned instead.
    fn send(&mut self, hotkeys: &[Hotkey], events: Emit) -> Vec<HotkeyAction> {
        let mut fired = Vec::new();
        let mut out = Vec::with_capacity(events.len());
        for (c, v) in events {
            let (pass, action) = self.filter.feed(hotkeys, c, to_vk(c), v);
            if pass {
                out.push(InputEvent::new(EventType::KEY.0, c, v));
            }
            fired.extend(action);
        }
        if !out.is_empty() {
            let _ = self.dev.emit(&out);
        }
        fired
    }
}

struct Shared {
    engine: Mutex<Engine>,
    capture: Mutex<Option<Capture>>,
    has_rules: AtomicBool,
    hotkeys: Mutex<Vec<Hotkey>>,
    /// Reports hotkeys, and wakes the UI thread for a capture, whose result it polls.
    notifier: Notifier,
}

/// What the device workers need; shared with the hotplug watcher, which starts more of them.
#[derive(Clone)]
struct Ctx {
    shared: Arc<Shared>,
    out: Arc<Mutex<Output>>,
    stop: Arc<AtomicBool>,
    /// Device nodes that have a worker, so a rescan does not grab them twice.
    active: Arc<Mutex<HashSet<PathBuf>>>,
    threads: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl Ctx {
    /// Grabs `device` and starts its worker. While a key is down on it the grab is left to the
    /// worker, which waits for the release (see [`try_grab`]).
    fn attach(&self, path: PathBuf, mut device: Device) -> std::io::Result<()> {
        device.set_nonblocking(true)?;
        let grabbed = try_grab(&mut device)?;
        lock(&self.active).insert(path.clone());
        let ctx = self.clone();
        let worker_path = path.clone();
        let spawned = std::thread::Builder::new().name("velqit-evdev".into()).spawn(move || {
            let ready = if grabbed { Ok(true) } else { grab_when_idle(&mut device, &ctx.stop) };
            match ready {
                Ok(true) => run_device(device, &ctx.shared, &ctx.out, &ctx.stop),
                Ok(false) => {}
                Err(e) => eprintln!("cannot grab {}: {e}", worker_path.display()),
            }
            lock(&ctx.active).remove(&worker_path);
            if !ctx.stop.load(Ordering::Relaxed) {
                // The keyboard went away: let go of what it was holding so nothing stays down.
                let actions = lock(&ctx.shared.engine).release_all();
                emit_actions(&mut lock(&ctx.out), actions);
            }
        });
        match spawned {
            Ok(t) => {
                let mut threads = lock(&self.threads);
                // Workers of unplugged keyboards have ended; do not keep their handles forever.
                threads.retain(|t| !t.is_finished());
                threads.push(t);
                Ok(())
            }
            Err(e) => {
                lock(&self.active).remove(&path);
                Err(e)
            }
        }
    }

    /// Grabs every keyboard that has no worker yet; returns how many were added and the last error.
    fn scan(&self) -> (usize, Option<std::io::Error>) {
        let mut added = 0;
        let mut error = None;
        for (path, device) in evdev::enumerate() {
            if !is_keyboard(&path, &device) || lock(&self.active).contains(&path) {
                continue;
            }
            match self.attach(path, device) {
                Ok(()) => added += 1,
                Err(e) => error = Some(e),
            }
        }
        (added, error)
    }
}

struct Running {
    ctx: Ctx,
    watcher: Option<JoinHandle<()>>,
}

impl Running {
    /// Stops the workers (dropping their devices releases the grab), then lets go of any
    /// output still held so nothing stays down once the virtual keyboard is gone.
    fn stop(self) {
        self.ctx.stop.store(true, Ordering::Relaxed);
        // The watcher first: it may still be adding workers.
        if let Some(w) = self.watcher {
            let _ = w.join();
        }
        let threads = std::mem::take(&mut *lock(&self.ctx.threads));
        for t in threads {
            let _ = t.join();
        }
        let actions = lock(&self.ctx.shared.engine).release_all();
        emit_actions(&mut lock(&self.ctx.out), actions);
    }
}

/// Grabs keyboards that are plugged in later. `/dev/input` is watched with inotify; the node
/// appears before udev has set its permissions, so the change of attributes counts as well.
fn watch_devices(ctx: Ctx) {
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
    while !ctx.stop.load(Ordering::Relaxed) {
        let mut pfd = libc::pollfd { fd: events.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: `pfd` is a valid pollfd and the count is 1.
        if unsafe { libc::poll(&mut pfd, 1, 200) } <= 0 {
            continue;
        }
        // The event contents do not matter, a rescan finds what changed.
        loop {
            match events.read(&mut buf) {
                Ok(n) if n > 0 => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => {
                    eprintln!("keyboard hotplug stopped: {e}");
                    return;
                }
                _ => break,
            }
        }
        // udev applies group and mode right after the node appears; give it a moment (in short
        // steps, so stopping does not have to wait for all of it).
        for _ in 0..6 {
            if ctx.stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        ctx.scan();
    }
}

/// Emits engine actions on the virtual keyboard (outside the normal event path). These are
/// releases, so no hotkeys are matched, but the filter still sees them.
fn emit_actions(out: &mut Output, actions: Vec<Action>) {
    let mut events = Vec::new();
    for a in actions {
        let (Action::Out(vk, down) | Action::Temp(vk, down)) = a;
        if let Some(c) = to_code(vk) {
            if matches!(a, Action::Out(..)) {
                out.held[c as usize] = down;
            }
            events.push((c, down as i32));
        }
    }
    out.send(&[], events);
}

pub struct Remapper {
    shared: Arc<Shared>,
    running: Mutex<Option<Running>>,
}

impl Remapper {
    pub fn new(notifier: Notifier) -> Self {
        let shared = Shared {
            engine: Mutex::new(Engine::new()),
            capture: Mutex::new(None),
            has_rules: AtomicBool::new(false),
            hotkeys: Mutex::new(Vec::new()),
            notifier,
        };
        Remapper { shared: Arc::new(shared), running: Mutex::new(None) }
    }

    /// Installs the rules and hotkeys and (re)starts or stops the keyboard grab; returns error
    /// messages.
    pub fn apply(&self, rules: &[RemapRule], hotkeys: Vec<Hotkey>) -> Vec<String> {
        *lock(&self.shared.hotkeys) = hotkeys;
        let mut engine = lock(&self.shared.engine);
        let mut errors = engine.set_rules(rules);
        // Only valid rules count: an invalid one alone must not grab the keyboards.
        self.shared.has_rules.store(engine.has_rules(), Ordering::Relaxed);
        drop(engine);
        if let Err(e) = self.reconcile() {
            errors.push(e);
        }
        errors
    }

    pub fn set_paused(&self, paused: bool) {
        lock(&self.shared.engine).set_paused(paused);
    }

    /// Starts recording; fails when the keyboards cannot be grabbed, since nothing could then be
    /// recorded (and the failure must not leave a capture behind that never completes).
    pub fn start_capture(&self) -> Result<(), String> {
        // Capture first, so no new output can start; then release the held ones, whose key-ups
        // the capture will swallow.
        *lock(&self.shared.capture) = Some(Capture::default());
        if let Some(r) = lock(&self.running).as_ref() {
            let actions = lock(&self.shared.engine).release_all();
            emit_actions(&mut lock(&r.ctx.out), actions);
        }
        if let Err(e) = self.reconcile() {
            *lock(&self.shared.capture) = None;
            return Err(e);
        }
        Ok(())
    }

    pub fn cancel_capture(&self) {
        *lock(&self.shared.capture) = None;
        let _ = self.reconcile();
    }

    pub fn poll_capture(&self) -> Option<Vec<u16>> {
        let keys = take_finished(&mut lock(&self.shared.capture))?;
        // The grab may no longer be needed.
        let _ = self.reconcile();
        Some(keys)
    }

    pub fn shutdown(&self) {
        if let Some(r) = lock(&self.running).take() {
            r.stop();
        }
    }

    /// Grabs the keyboards while there is something to do (rules, hotkeys or a capture),
    /// releases them otherwise. The default settings have hotkeys, so a default setup grabs;
    /// clearing all hotkeys and rules leaves the keyboards alone.
    fn reconcile(&self) -> Result<(), String> {
        let mut running = lock(&self.running);
        let want = self.shared.has_rules.load(Ordering::Relaxed) || !lock(&self.shared.hotkeys).is_empty() || lock(&self.shared.capture).is_some();
        // Rules and capture state are read live by the workers, so only start or stop.
        match (want, running.is_some()) {
            (true, false) => *running = Some(start(&self.shared)?),
            (false, true) => running.take().unwrap().stop(),
            _ => {}
        }
        Ok(())
    }
}

const PERMISSION_HINT: &str = "/dev/input/event* と /dev/uinput へのアクセス権限が必要です(inputグループへの追加など)";

fn start(shared: &Arc<Shared>) -> Result<Running, String> {
    // The virtual keyboard has to be able to send every key any keyboard may have (numpad, media
    // keys, ...), including ones plugged in later, or those keys would be lost. The button
    // ranges (0x100..0x160, BTN_DPAD_* at 0x220..0x224 and BTN_TRIGGER_HAPPY from 0x2c0) are
    // left out so the device is not taken for a mouse or a game controller.
    let mut keys = AttributeSet::<KeyCode>::new();
    for code in (1..0x100).chain(0x160..0x220).chain(0x224..0x2c0) {
        keys.insert(KeyCode::new(code));
    }
    let dev = VirtualDevice::builder()
        .and_then(|b| b.name(VIRTUAL_NAME).with_keys(&keys))
        .and_then(|b| b.build())
        .map_err(|e| format!("仮想キーボードを作成できません ({e}): {PERMISSION_HINT}"))?;
    let out = Arc::new(Mutex::new(Output { dev, held: [false; CODE_COUNT], filter: Filter::new(CODE_COUNT) }));
    let ctx = Ctx {
        shared: shared.clone(),
        out,
        stop: Arc::new(AtomicBool::new(false)),
        active: Arc::new(Mutex::new(HashSet::new())),
        threads: Arc::new(Mutex::new(Vec::new())),
    };
    let (added, error) = ctx.scan();
    if added == 0 {
        let message = match error {
            Some(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                format!("キーボードを占有できません ({e}): 他のキーリマップツール(xremap, keyd など)が使用中です")
            }
            Some(e) => format!("キーボードを占有できません ({e}): {PERMISSION_HINT}"),
            None => format!("キーボードデバイスを開けません: {PERMISSION_HINT}"),
        };
        Running { ctx, watcher: None }.stop();
        return Err(message);
    }
    let watcher_ctx = ctx.clone();
    let watcher = std::thread::Builder::new().name("velqit-hotplug".into()).spawn(move || watch_devices(watcher_ctx)).ok();
    Ok(Running { ctx, watcher })
}

/// A physical keyboard. Virtual devices (uinput, e.g. the output of xremap or keyd, and our
/// own) are left alone: grabbing another remapper's output while it grabs ours sends every key
/// round in a loop between the two, which leaves the keyboard dead or repeating a key.
fn is_keyboard(path: &Path, dev: &Device) -> bool {
    dev.name() != Some(VIRTUAL_NAME) && !is_virtual(path) && dev.supported_keys().is_some_and(|k| k.contains(KeyCode::KEY_A) && k.contains(KeyCode::KEY_ENTER))
}

/// Whether the device node `/dev/input/eventN` belongs to a virtual (software) input device.
fn is_virtual(path: &Path) -> bool {
    let Some(name) = path.file_name() else { return false };
    std::fs::canonicalize(Path::new("/sys/class/input").join(name)).is_ok_and(|p| p.starts_with("/sys/devices/virtual"))
}

/// Grabs `dev` unless one of its keys is down; returns whether it did.
///
/// A key held while the grab starts would stay down for good: the compositor saw its press on
/// the physical keyboard, but its release only reaches us (and a release from the virtual
/// keyboard does not count for the physical one), so it repeats forever (e.g. the Enter that
/// launched velqit from a terminal) or, for a modifier, turns every key into a shortcut.
fn try_grab(dev: &mut Device) -> std::io::Result<bool> {
    if dev.get_key_state()?.iter().next().is_some() {
        return Ok(false);
    }
    // Everything queued so far has already reached the compositor; replaying it after the grab
    // would type it twice.
    drain(dev)?;
    dev.grab()?;
    // A key pressed between the check and the grab: let go and wait for it as well.
    if dev.get_key_state()?.iter().next().is_some() {
        dev.ungrab()?;
        return Ok(false);
    }
    Ok(true)
}

/// Retries [`try_grab`] until it succeeds; returns false when stopped first.
fn grab_when_idle(dev: &mut Device, stop: &AtomicBool) -> std::io::Result<bool> {
    while !try_grab(dev)? {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(true)
}

/// Discards the events waiting on the (non-blocking) device.
fn drain(dev: &mut Device) -> std::io::Result<()> {
    loop {
        match dev.fetch_events() {
            Ok(it) => {
                if it.count() == 0 {
                    return Ok(());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

fn run_device(mut dev: Device, shared: &Shared, out: &Mutex<Output>, stop: &AtomicBool) {
    let fd = dev.as_raw_fd();
    while !stop.load(Ordering::Relaxed) {
        let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: `pfd` is a valid pollfd and the count is 1.
        let n = unsafe { libc::poll(&mut pfd, 1, 50) };
        if n <= 0 {
            continue;
        }
        let events: Vec<InputEvent> = match dev.fetch_events() {
            Ok(it) => it.collect(),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => continue,
            Err(_) => return, // device unplugged
        };
        for ev in events.iter().filter(|e| e.event_type() == EventType::KEY) {
            handle_key(shared, out, ev.code(), ev.value());
        }
    }
    // Dropping `dev` releases the grab.
}

fn handle_key(shared: &Shared, out: &Mutex<Output>, code: u16, value: i32) {
    let fired = {
        let mut out = lock(out);
        let emit = {
            if let Some(cap) = lock(&shared.capture).as_mut() {
                // Recording a combination for the editor: swallow every key.
                if let (Some(vk), true) = (to_vk(code), value != 2) {
                    cap.feed(vk, value != 0);
                    shared.notifier.wake();
                }
                return;
            }
            let mut engine = lock(&shared.engine);
            let Output { held, .. } = &mut *out;
            process(&mut engine, held, code, value)
        };
        if emit.is_empty() {
            return;
        }
        let hotkeys = lock(&shared.hotkeys);
        out.send(&hotkeys, emit)
    };
    // Outside the locks: the UI side may call back into the remapper.
    for action in fired {
        shared.notifier.send(Event::Hotkey(action));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(rules: &[(&str, &str)]) -> Engine {
        let mut e = Engine::new();
        let rules: Vec<RemapRule> = rules.iter().map(|(f, t)| RemapRule { enabled: true, from: f.to_string(), to: t.to_string() }).collect();
        assert!(e.set_rules(&rules).is_empty());
        e
    }

    const CAPS: u16 = 58;
    const LCTRL: u16 = 29;
    const KEY_H: u16 = 35;
    const KEY_LEFT: u16 = 105;
    const HENKAN: u16 = 92;

    #[test]
    fn unmapped_keys_pass_through() {
        let mut e = engine(&[("CapsLock", "LCtrl")]);
        let mut held = [false; CODE_COUNT];
        assert_eq!(process(&mut e, &mut held, 200, 1), vec![(200, 1)]);
        assert_eq!(process(&mut e, &mut held, KEY_H, 1), vec![(KEY_H, 1)]);
    }

    #[test]
    fn plain_remap_with_repeat() {
        let mut e = engine(&[("CapsLock", "LCtrl")]);
        let mut held = [false; CODE_COUNT];
        assert_eq!(process(&mut e, &mut held, CAPS, 1), vec![(LCTRL, 1)]);
        assert_eq!(process(&mut e, &mut held, CAPS, 2), vec![(LCTRL, 2)]);
        assert_eq!(process(&mut e, &mut held, CAPS, 0), vec![(LCTRL, 0)]);
    }

    #[test]
    fn prefix_layer() {
        let mut e = engine(&[("Henkan+H", "Left")]);
        let mut held = [false; CODE_COUNT];
        assert!(process(&mut e, &mut held, HENKAN, 1).is_empty());
        assert_eq!(process(&mut e, &mut held, KEY_H, 1), vec![(KEY_LEFT, 1)]);
        assert_eq!(process(&mut e, &mut held, KEY_H, 0), vec![(KEY_LEFT, 0)]);
        assert!(process(&mut e, &mut held, HENKAN, 0).is_empty());
    }
}
