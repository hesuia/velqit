//! The Slint side: owns the shared data, creates windows lazily and reacts to platform events.
//!
//! No window exists until the first hotkey / tray action (or startup without `--hidden`),
//! which keeps the resident memory of a hidden tray app small.

use crate::clipboard::{self, ClipItem};
use crate::model::{self, Data};
use crate::platform::{self, Event, HotkeyAction, Platform, Waker};
use crate::MainWindow;
use crossbeam_channel::Receiver;
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

struct State {
    data: Data,
    dirty: bool,
    platform: Platform,
    clip_rx: Receiver<ClipItem>,
    ev_rx: Receiver<Event>,
    window: Option<MainWindow>,
    errors: Vec<String>,
    last_expire: std::time::Instant,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static TIMER: RefCell<Option<Timer>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

/// Runs the event loop until the user quits from the tray.
pub fn run(data: Data, start_hidden: bool) {
    // The platform code needs the event loop to exist (it removes winit's raw-input
    // registration), so everything else starts from inside the loop.
    Timer::single_shot(Duration::ZERO, move || start(data, start_hidden));
    slint::run_event_loop_until_quit().expect("event loop");
    with_state(|s| {
        save(s);
        s.platform.shutdown();
    });
}

fn start(data: Data, start_hidden: bool) {
    let (clip_tx, clip_rx) = crossbeam_channel::unbounded();
    let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
    // Background threads queue work, then ask the UI thread to drain it.
    let wake: Waker = Arc::new(|| {
        let _ = slint::invoke_from_event_loop(pump);
    });
    clipboard::configure(&data.settings);
    clipboard::spawn_watcher(clip_tx, wake.clone());
    let platform = Platform::start(wake, ev_tx);
    let errors = platform.apply(&data.settings);
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            data,
            dirty: false,
            platform,
            clip_rx,
            ev_rx,
            window: None,
            errors,
            last_expire: std::time::Instant::now(),
        })
    });
    // Periodic work: debounced save, note expiry, daily backup.
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), || {
        with_state(tick);
    });
    TIMER.with(|t| *t.borrow_mut() = Some(timer));
    if !start_hidden {
        show_main();
    }
}

fn pump() {
    // Collect first so no borrow of STATE is held while windows are shown.
    let events: Vec<Event> = with_state(|s| {
        while let Ok(item) = s.clip_rx.try_recv() {
            s.data.push_item(item.kind, item.text, item.source);
            s.dirty = true;
        }
        s.ev_rx.try_iter().collect()
    })
    .unwrap_or_default();
    for ev in events {
        match ev {
            Event::Hotkey(HotkeyAction::Clipboard | HotkeyAction::Snippets | HotkeyAction::NewNote)
            | Event::TrayOpen => show_main(),
            Event::TrayQuit => {
                let _ = slint::quit_event_loop();
            }
        }
    }
}

fn tick(s: &mut State) {
    if s.last_expire.elapsed() > Duration::from_secs(60) {
        s.last_expire = std::time::Instant::now();
        s.dirty |= s.data.expire_notes();
        auto_backup(&s.data);
    }
    if s.dirty {
        save(s);
    }
}

fn save(s: &mut State) {
    match s.data.save() {
        Ok(()) => s.dirty = false,
        Err(e) => eprintln!("save failed: {e}"),
    }
}

/// Writes a backup when the newest one is more than a day old (and there is data worth saving).
fn auto_backup(data: &Data) {
    if !data.settings.auto_backup || data.is_empty() {
        return;
    }
    let latest = Data::list_backups(&Data::backups_dir()).first().map(|b| b.time);
    if latest.is_none_or(|t| model::now().saturating_sub(t) > 86400)
        && let Err(e) = data.backup_to(&Data::backups_dir(), data.settings.backup_keep)
    {
        eprintln!("backup failed: {e}");
    }
}

fn show_main() {
    with_state(|s| {
        let errors = s.errors.join(" / ");
        let w = s.window.get_or_insert_with(|| {
            let w = MainWindow::new().expect("create window");
            // The close button only hides; quitting is done from the tray.
            w.window().on_close_requested(|| slint::CloseRequestResponse::HideWindow);
            w
        });
        w.set_status(errors.into());
        let _ = w.show();
        w.window().set_minimized(false);
    });
    // winit may re-register raw input when a window is created, which silences the keyboard hook.
    platform::reapply_raw_input_fix();
}
