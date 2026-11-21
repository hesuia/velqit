//! Key remapping on Linux: physical keyboards are grabbed through evdev and every event is
//! re-emitted through a uinput virtual keyboard after passing through the shared
//! [`Engine`]. This works on X11, Wayland and the console alike, but needs read access to
//! `/dev/input/event*` and write access to `/dev/uinput` (e.g. membership of the `input`
//! group or a udev rule).
//!
//! Key codes in the engine are Windows virtual-key codes; [`maps`] translates them to evdev
//! codes. The table assumes a Japanese (JIS) keyboard layout, matching the key names.

use super::Notify;
use super::hotkey::{Filter, Hotkey};
use crate::model::RemapRule;
use crate::platform::{Event, HotkeyAction, Waker};
use crate::remap::{Action, Capture, Engine};
use evdev::{AttributeSet, Device, EventType, InputEvent, KeyCode, uinput::VirtualDevice};
use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;

const VIRTUAL_NAME: &str = "velqit virtual keyboard";
const CODE_COUNT: usize = 768;

/// (Windows virtual-key code, evdev key code). When several entries share a code or a
/// virtual key, the first one wins for that direction.
#[rustfmt::skip]
const PAIRS: &[(u16, u16)] = &[
    (0x1B, 1), (0x09, 15), (0x14, 58), (0x20, 57), (0x0D, 28), (0x08, 14),
    (0x2D, 110), (0x2E, 111), (0x24, 102), (0x23, 107), (0x21, 104), (0x22, 109),
    (0x25, 105), (0x26, 103), (0x27, 106), (0x28, 108),
    (0xA0, 42), (0xA1, 54), (0xA2, 29), (0xA3, 97), (0xA4, 56), (0xA5, 100),
    (0x5B, 125), (0x5C, 126), (0x5D, 127),
    (0x1D, 94), (0x1C, 92), (0x15, 90), (0xF3, 85), (0xF4, 85),
    (0x2C, 99), (0x91, 70), (0x13, 119), (0x90, 69),
    // F1-F10, F11, F12, F13-F24
    (0x70, 59), (0x71, 60), (0x72, 61), (0x73, 62), (0x74, 63), (0x75, 64), (0x76, 65),
    (0x77, 66), (0x78, 67), (0x79, 68), (0x7A, 87), (0x7B, 88),
    (0x7C, 183), (0x7D, 184), (0x7E, 185), (0x7F, 186), (0x80, 187), (0x81, 188),
    (0x82, 189), (0x83, 190), (0x84, 191), (0x85, 192), (0x86, 193), (0x87, 194),
    // Letters
    (0x41, 30), (0x42, 48), (0x43, 46), (0x44, 32), (0x45, 18), (0x46, 33), (0x47, 34),
    (0x48, 35), (0x49, 23), (0x4A, 36), (0x4B, 37), (0x4C, 38), (0x4D, 50), (0x4E, 49),
    (0x4F, 24), (0x50, 25), (0x51, 16), (0x52, 19), (0x53, 31), (0x54, 20), (0x55, 22),
    (0x56, 47), (0x57, 17), (0x58, 45), (0x59, 21), (0x5A, 44),
    // Digits 0-9
    (0x30, 11), (0x31, 2), (0x32, 3), (0x33, 4), (0x34, 5), (0x35, 6), (0x36, 7), (0x37, 8),
    (0x38, 9), (0x39, 10),
    // Symbols (JIS positions)
    (0xBD, 12), (0xDE, 13), (0xDC, 124), (0xC0, 26), (0xDB, 27), (0xBB, 39), (0xBA, 40),
    (0xDD, 43), (0xBC, 51), (0xBE, 52), (0xBF, 53), (0xE2, 89),
    (0xAD, 113), (0xAE, 114), (0xAF, 115), (0xB0, 163), (0xB1, 165), (0xB3, 164),
    // The engine's mask key (unassigned VK 0xE8), tapped so releasing a lone Alt/Super that
    // was used as a remap modifier does not open a menu or the overview. KEY_UNKNOWN has no
    // keysym, so the tap only breaks the "pressed alone" state.
    (0xE8, 240),
];

struct Maps {
    vk_to_code: [u16; 256],
    code_to_vk: [u16; CODE_COUNT],
}

fn maps() -> &'static Maps {
    static MAPS: OnceLock<Maps> = OnceLock::new();
    MAPS.get_or_init(|| {
        let mut m = Maps { vk_to_code: [0; 256], code_to_vk: [0; CODE_COUNT] };
        for &(vk, code) in PAIRS {
            if m.vk_to_code[vk as usize] == 0 {
                m.vk_to_code[vk as usize] = code;
            }
            if m.code_to_vk[code as usize] == 0 {
                m.code_to_vk[code as usize] = vk;
            }
        }
        m
    })
}

fn to_vk(code: u16) -> Option<u16> {
    maps().code_to_vk.get(code as usize).copied().filter(|&v| v != 0)
}

fn to_code(vk: u16) -> Option<u16> {
    maps().vk_to_code.get(vk as usize).copied().filter(|&c| c != 0)
}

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
    notify: Notify,
    /// Wakes the UI thread, which polls the capture for its result (there is no event for it).
    wake: Waker,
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
    /// Grabs `device` and starts its worker.
    fn attach(&self, path: PathBuf, mut device: Device) -> std::io::Result<()> {
        device.set_nonblocking(true)?;
        device.grab()?;
        lock(&self.active).insert(path.clone());
        let ctx = self.clone();
        let worker_path = path.clone();
        let spawned = std::thread::Builder::new().name("velqit-evdev".into()).spawn(move || {
            run_device(device, &ctx.shared, &ctx.out, &ctx.stop);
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
            if !is_keyboard(&device) || lock(&self.active).contains(&path) {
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

/// Locks, ignoring poisoning: the guarded state stays usable after a panicked worker.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Remapper {
    shared: Arc<Shared>,
    running: Mutex<Option<Running>>,
}

impl Remapper {
    pub fn new(notify: Notify, wake: Waker) -> Self {
        let shared = Shared {
            engine: Mutex::new(Engine::new()),
            capture: Mutex::new(None),
            has_rules: AtomicBool::new(false),
            hotkeys: Mutex::new(Vec::new()),
            notify,
            wake,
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
        let keys = {
            let mut cap = lock(&self.shared.capture);
            if !cap.as_ref().is_some_and(|c| c.done) {
                return None;
            }
            cap.take().map(|c| c.keys)
        };
        let _ = self.reconcile();
        keys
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
    // ranges (0x100..0x160 and BTN_TRIGGER_HAPPY from 0x2c0) are left out so the device is not
    // taken for a mouse or a game controller.
    let mut keys = AttributeSet::<KeyCode>::new();
    for code in (1..0x100).chain(0x160..0x2c0) {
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

fn is_keyboard(dev: &Device) -> bool {
    dev.name() != Some(VIRTUAL_NAME) && dev.supported_keys().is_some_and(|k| k.contains(KeyCode::KEY_A) && k.contains(KeyCode::KEY_ENTER))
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
                    (shared.wake)();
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
        (shared.notify)(Event::Hotkey(action));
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
    fn named_keys_translate_both_ways() {
        for k in crate::keys::KEYS {
            // Eisu and Grave-style keys have no JIS evdev equivalent.
            if k.name == "Eisu" {
                continue;
            }
            let code = to_code(k.vk).unwrap_or_else(|| panic!("{} has no evdev code", k.name));
            assert!((code as usize) < CODE_COUNT);
            // Zenkaku and Hankaku share one physical key; the first name wins on input.
            if k.name != "Hankaku" {
                assert_eq!(to_vk(code), Some(k.vk), "{}", k.name);
            }
        }
    }

    #[test]
    fn mask_key_is_emitted() {
        assert_eq!(to_code(0xE8), Some(240));
    }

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
