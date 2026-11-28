//! Key remapping on Linux: physical keyboards are grabbed through evdev and every event is
//! re-emitted through a uinput virtual keyboard after passing through the shared
//! [`Engine`]. This works on X11, Wayland and the console alike, but needs read access to
//! `/dev/input/event*` and write access to `/dev/uinput` (e.g. membership of the `input`
//! group or a udev rule).
//!
//! Key codes in the engine are Windows virtual-key codes; [`keymap`](super::keymap) translates
//! them to evdev codes.

use super::device::{self, grab_when_idle, is_keyboard, poll_readable, try_grab};
use super::hotkey::Filter;
use super::keymap::{CODE_COUNT, to_code, to_vk};
use crate::model::RemapRule;
use crate::platform::common::{Hotkey, Notifier, lock, take_finished};
use crate::platform::{Event, HotkeyAction};
use crate::remap::{Action, Capture, Engine};
use evdev::{Device, EventType, InputEvent, uinput::VirtualDevice};
use std::collections::HashSet;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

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
        let spawned = std::thread::Builder::new().name("velqit-evdev".into()).spawn(move || ctx.worker(worker_path, device, grabbed));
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

    /// Runs one keyboard until it goes away or the remapper stops.
    fn worker(self, path: PathBuf, mut device: Device, grabbed: bool) {
        let ready = grabbed
            || grab_when_idle(&mut device, &self.stop).unwrap_or_else(|e| {
                eprintln!("cannot grab {}: {e}", path.display());
                false
            });
        if ready {
            run_device(device, &self.shared, &self.out, &self.stop);
        }
        lock(&self.active).remove(&path);
        if !self.stop.load(Ordering::Relaxed) {
            // The keyboard went away: let go of what it was holding so nothing stays down.
            let actions = lock(&self.shared.engine).release_all();
            emit_actions(&mut lock(&self.out), actions);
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
    let dev = device::virtual_keyboard().map_err(|e| format!("仮想キーボードを作成できません ({e}): {PERMISSION_HINT}"))?;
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
            Some(e) if e.raw_os_error() == Some(libc::EBUSY) => format!("キーボードを占有できません ({e}): 他のキーリマップツールが使用中です"),
            Some(e) => format!("キーボードを占有できません ({e}): {PERMISSION_HINT}"),
            None => format!("キーボードデバイスを開けません: {PERMISSION_HINT}"),
        };
        Running { ctx, watcher: None }.stop();
        return Err(message);
    }
    // Keyboards plugged in later.
    let watcher_ctx = ctx.clone();
    let stop = ctx.stop.clone();
    let watcher = std::thread::Builder::new().name("velqit-hotplug".into()).spawn(move || device::watch(&stop, || _ = watcher_ctx.scan())).ok();
    Ok(Running { ctx, watcher })
}

fn run_device(mut dev: Device, shared: &Shared, out: &Mutex<Output>, stop: &AtomicBool) {
    let fd = dev.as_raw_fd();
    while !stop.load(Ordering::Relaxed) {
        if !poll_readable(fd, 50) {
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
