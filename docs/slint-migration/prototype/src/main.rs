//! Throwaway prototype: can Slint (software renderer) replace egui for velqit?
//! Checks: resident memory with no window, lazy window creation, IME + horizontal scroll
//! in TextEdit, a second always-on-top window, and whether WH_KEYBOARD_LL still fires.

#![windows_subsystem = "windows"]

mod win;

use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

slint::include_modules!();

thread_local! {
    static MAIN: RefCell<Option<MainWindow>> = const { RefCell::new(None) };
    static NOTES: RefCell<Vec<NoteWindow>> = const { RefCell::new(Vec::new()) };
    static TICK: RefCell<Option<Timer>> = const { RefCell::new(None) };
}

/// Called from the platform thread.
pub fn on_show() {
    let _ = slint::invoke_from_event_loop(show_main);
}

pub fn on_quit() {
    let _ = slint::quit_event_loop();
}

fn build_main() -> MainWindow {
    let w = MainWindow::new().unwrap();
    let rows: Vec<SharedString> = (0..5000).map(|i| format!("{i:04}  クリップボード履歴のサンプル行 — sample entry").into()).collect();
    w.set_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
    w.on_open_note(|| {
        let n = NoteWindow::new().unwrap();
        n.show().unwrap();
        NOTES.with(|v| v.borrow_mut().push(n));
        win::unregister_raw_input();
    });

    let weak = w.as_weak();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        if let Some(w) = weak.upgrade() {
            use std::sync::atomic::Ordering::Relaxed;
            let (ws, private) = win::memory_mb();
            w.set_status(
                format!(
                    "キー入力検知: {} 回 (最後 VK 0x{:02X})   メモリ: ワーキングセット {:.1} MB / プライベート {:.1} MB",
                    win::KEY_COUNT.load(Relaxed),
                    win::LAST_VK.load(Relaxed),
                    ws,
                    private
                )
                .into(),
            );
        }
    });
    TICK.with(|t| *t.borrow_mut() = Some(timer));
    w
}

fn show_main() {
    MAIN.with(|m| {
        let mut m = m.borrow_mut();
        let w = m.get_or_insert_with(build_main);
        w.show().unwrap();
        w.window().set_minimized(false);
    });
    // winit may (re-)register raw input when a window is created.
    if !std::env::args().any(|a| a == "--keep-raw-input") {
        win::unregister_raw_input();
    }
}

fn main() {
    if !win::ensure_single_instance() {
        return;
    }
    let show_now = std::env::args().any(|a| a == "--show");
    // The platform thread posts into the event loop, so start it from inside the loop.
    Timer::single_shot(Duration::ZERO, move || {
        win::start();
        if !std::env::args().any(|a| a == "--keep-raw-input") {
            win::unregister_raw_input();
        }
        if show_now {
            show_main();
        }
    });
    slint::run_event_loop_until_quit().unwrap();
}
