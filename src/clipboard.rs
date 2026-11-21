//! Background clipboard watcher (text and copied files) and clipboard writers.
//!
//! On Windows the platform thread calls [`notify`] on `WM_CLIPBOARDUPDATE`, so changes are picked
//! up immediately; the timeout only guards against a missed notification. Other platforms poll.

use crate::model::{ClipEntry, ClipKind, Settings, Source};
use crossbeam_channel::Sender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::Duration;

static WAKE: OnceLock<Sender<()>> = OnceLock::new();
static RECORD_FILES: AtomicBool = AtomicBool::new(true);
static EXCLUDED: RwLock<Vec<String>> = RwLock::new(Vec::new());
static LAST_SOURCE: Mutex<String> = Mutex::new(String::new());

/// Something new on the clipboard, ready to be added to the history.
pub struct ClipItem {
    pub kind: ClipKind,
    /// For files, one path per line.
    pub text: String,
    pub source: Source,
}

/// Tells the watcher that the clipboard content changed.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub fn notify() {
    if let Some(tx) = WAKE.get() {
        let _ = tx.try_send(());
    }
}

static PAUSED: AtomicBool = AtomicBool::new(false);

/// While paused, copies are not recorded (and are not recorded retroactively on resume).
pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::Relaxed);
}

pub fn is_paused() -> bool {
    PAUSED.load(Ordering::Relaxed)
}

/// Pushes the recording-related settings to the watcher thread.
pub fn configure(s: &Settings) {
    RECORD_FILES.store(s.record_files, Ordering::Relaxed);
    if let Ok(mut ex) = EXCLUDED.write() {
        *ex = s.excluded_apps.iter().map(|a| normalize_app(a)).filter(|a| !a.is_empty()).collect();
    }
}

/// Lower-cases and strips any directory part so `C:\Apps\KeePass.exe` matches `keepass.exe`.
pub fn normalize_app(name: &str) -> String {
    name.trim().rsplit(['\\', '/']).next().unwrap_or("").to_lowercase()
}

/// Executable name of the app that produced the most recent clipboard change.
pub fn last_source() -> String {
    LAST_SOURCE.lock().map(|s| s.clone()).unwrap_or_default()
}

fn is_excluded(source: &str) -> bool {
    !source.is_empty() && EXCLUDED.read().is_ok_and(|ex| ex.iter().any(|a| a == source))
}

/// Retries while another process holds the clipboard open.
fn retry<T>(mut f: impl FnMut() -> Result<T, arboard::Error>) -> Option<T> {
    for _ in 0..5 {
        match f() {
            Ok(v) => return Some(v),
            Err(arboard::Error::ClipboardOccupied) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return None,
        }
    }
    None
}

/// Reads the richest supported content: files (one path per line), then text.
fn read_clip(clip: &mut arboard::Clipboard) -> Option<(ClipKind, String)> {
    if RECORD_FILES.load(Ordering::Relaxed)
        && let Some(files) = retry(|| clip.get().file_list())
        && !files.is_empty()
    {
        let files: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
        return Some((ClipKind::Files, files.join("\n")));
    }
    retry(|| clip.get_text()).map(|t| (ClipKind::Text, t))
}

pub fn spawn_watcher(tx: Sender<ClipItem>, wake: crate::platform::Waker) {
    let (wake_tx, wake_rx) = crossbeam_channel::bounded(1);
    let _ = WAKE.set(wake_tx);
    std::thread::spawn(move || {
        let mut clip = None;
        // What was last seen, so polling an unchanged clipboard does nothing.
        let mut last: Option<(ClipKind, String)> = None;
        loop {
            if clip.is_none() {
                clip = arboard::Clipboard::new().ok();
            }
            if let Some((kind, text)) = clip.as_mut().and_then(read_clip)
                && last.as_ref().is_none_or(|(k, t)| *k != kind || *t != text)
            {
                last = Some((kind, text.clone()));
                let source = crate::platform::clipboard_source();
                if let Ok(mut s) = LAST_SOURCE.lock()
                    && !source.app.is_empty()
                {
                    s.clone_from(&source.app);
                }
                // Password managers mark secrets so that history tools skip them.
                let skip = is_paused() || crate::platform::clipboard_is_sensitive() || is_excluded(&source.app);
                if !skip && !text.trim().is_empty() {
                    if tx.send(ClipItem { kind, text, source }).is_err() {
                        return;
                    }
                    wake();
                }
            }
            // Asked each time: whether changes are reported is only known once the platform started.
            let _ = wake_rx.recv_timeout(crate::platform::clipboard_idle_poll());
        }
    });
}

pub fn set_text(text: &str) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).map_err(|e| e.to_string())
}

/// The current clipboard text, if it holds any.
pub fn get_text() -> Option<String> {
    let mut clip = arboard::Clipboard::new().ok()?;
    retry(|| clip.get_text())
}

/// Puts a history entry back on the clipboard in its original form.
pub fn set_entry(e: &ClipEntry) -> Result<(), String> {
    match e.kind {
        ClipKind::Text => set_text(&e.text),
        ClipKind::Files => {
            let paths: Vec<&str> = e.text.lines().collect();
            arboard::Clipboard::new().and_then(|mut c| c.set().file_list(&paths)).map_err(|e| e.to_string())
        }
    }
}
