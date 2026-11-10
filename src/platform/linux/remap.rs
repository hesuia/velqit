//! Key remapping on Linux: physical keyboards are grabbed through evdev and every event is
//! re-emitted through a uinput virtual keyboard after passing through the shared
//! [`Engine`]. This works on X11, Wayland and the console alike, but needs read access to
//! `/dev/input/event*` and write access to `/dev/uinput` (e.g. membership of the `input`
//! group or a udev rule).
//!
//! Key codes in the engine are Windows virtual-key codes; [`maps`] translates them to evdev
//! codes. The table assumes a Japanese (JIS) keyboard layout, matching the key names.

use crate::model::RemapRule;
use crate::remap::{Action, Capture, Engine};
use evdev::{AttributeSet, Device, EventType, InputEvent, KeyCode, uinput::VirtualDevice};
use std::os::fd::AsRawFd;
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
}

struct Shared {
    engine: Mutex<Engine>,
    capture: Mutex<Option<Capture>>,
    has_rules: AtomicBool,
}

struct Running {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Running {
    fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads {
            let _ = t.join();
        }
    }
}

pub struct Remapper {
    shared: Arc<Shared>,
    running: Mutex<Option<Running>>,
}

impl Remapper {
    pub fn new() -> Self {
        let shared = Shared { engine: Mutex::new(Engine::new()), capture: Mutex::new(None), has_rules: AtomicBool::new(false) };
        Remapper { shared: Arc::new(shared), running: Mutex::new(None) }
    }

    /// Installs the rules and (re)starts or stops the keyboard grab; returns error messages.
    pub fn apply(&self, rules: &[RemapRule]) -> Vec<String> {
        let mut errors = self.shared.engine.lock().unwrap().set_rules(rules);
        self.shared.has_rules.store(rules.iter().any(|r| r.enabled), Ordering::Relaxed);
        if let Err(e) = self.reconcile() {
            errors.push(e);
        }
        errors
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.engine.lock().unwrap().set_paused(paused);
    }

    pub fn start_capture(&self) {
        *self.shared.capture.lock().unwrap() = Some(Capture::default());
        let _ = self.reconcile();
    }

    pub fn cancel_capture(&self) {
        *self.shared.capture.lock().unwrap() = None;
        let _ = self.reconcile();
    }

    pub fn poll_capture(&self) -> Option<Vec<u16>> {
        let keys = {
            let mut cap = self.shared.capture.lock().unwrap();
            if !cap.as_ref().is_some_and(|c| c.done) {
                return None;
            }
            cap.take().map(|c| c.keys)
        };
        let _ = self.reconcile();
        keys
    }

    pub fn shutdown(&self) {
        if let Some(r) = self.running.lock().unwrap().take() {
            r.stop();
        }
    }

    /// Grabs the keyboards while there is something to do (rules or a capture), releases
    /// them otherwise so a plain session never depends on us.
    fn reconcile(&self) -> Result<(), String> {
        let mut running = self.running.lock().unwrap();
        let want = self.shared.has_rules.load(Ordering::Relaxed) || self.shared.capture.lock().unwrap().is_some();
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
    let mut keys = AttributeSet::<KeyCode>::new();
    for &(_, code) in PAIRS {
        keys.insert(KeyCode::new(code));
    }
    let dev = VirtualDevice::builder()
        .and_then(|b| b.name(VIRTUAL_NAME).with_keys(&keys))
        .and_then(|b| b.build())
        .map_err(|e| format!("仮想キーボードを作成できません ({e}): {PERMISSION_HINT}"))?;
    let out = Arc::new(Mutex::new(Output { dev, held: [false; CODE_COUNT] }));

    let stop_flag = Arc::new(AtomicBool::new(false));
    let mut threads = Vec::new();
    for (_, mut device) in evdev::enumerate() {
        if !is_keyboard(&device) || device.set_nonblocking(true).is_err() || device.grab().is_err() {
            continue;
        }
        let (shared, out, stop) = (shared.clone(), out.clone(), stop_flag.clone());
        match std::thread::Builder::new().name("velqit-evdev".into()).spawn(move || run_device(device, &shared, &out, &stop)) {
            Ok(t) => threads.push(t),
            Err(e) => {
                Running { stop: stop_flag.clone(), threads }.stop();
                return Err(e.to_string());
            }
        }
    }
    if threads.is_empty() {
        return Err(format!("キーボードデバイスを開けません: {PERMISSION_HINT}"));
    }
    Ok(Running { stop: stop_flag, threads })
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
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(_) => return, // device unplugged
        };
        for ev in events.iter().filter(|e| e.event_type() == EventType::KEY) {
            handle_key(shared, out, ev.code(), ev.value());
        }
    }
    // Dropping `dev` releases the grab.
}

fn handle_key(shared: &Shared, out: &Mutex<Output>, code: u16, value: i32) {
    let mut out = out.lock().unwrap();
    let emit = {
        if let Some(cap) = shared.capture.lock().unwrap().as_mut() {
            // Recording a combination for the editor: swallow every key.
            if let (Some(vk), true) = (to_vk(code), value != 2) {
                cap.feed(vk, value != 0);
            }
            return;
        }
        let mut engine = shared.engine.lock().unwrap();
        let Output { held, .. } = &mut *out;
        process(&mut engine, held, code, value)
    };
    if emit.is_empty() {
        return;
    }
    let events: Vec<InputEvent> = emit.into_iter().map(|(c, v)| InputEvent::new(EventType::KEY.0, c, v)).collect();
    let _ = out.dev.emit(&events);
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
