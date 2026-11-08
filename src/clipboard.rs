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
#[cfg_attr(not(windows), allow(dead_code))]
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

enum Read {
    Text(String),
    Files(Vec<String>),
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

/// Reads the richest supported content: files, then text.
fn read_clip(clip: &mut arboard::Clipboard) -> Option<Read> {
    if RECORD_FILES.load(Ordering::Relaxed)
        && let Some(files) = retry(|| clip.get().file_list())
    {
        let files: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
        if !files.is_empty() {
            return Some(Read::Files(files));
        }
    }
    retry(|| clip.get_text()).map(Read::Text)
}

pub fn spawn_watcher(tx: Sender<ClipItem>, wake: crate::platform::Waker) {
    let (wake_tx, wake_rx) = crossbeam_channel::bounded(1);
    let _ = WAKE.set(wake_tx);
    let idle = Duration::from_millis(if cfg!(windows) { 5000 } else { 400 });
    std::thread::spawn(move || {
        let mut clip = None;
        let mut last = String::new();
        loop {
            if clip.is_none() {
                clip = arboard::Clipboard::new().ok();
            }
            if let Some(read) = clip.as_mut().and_then(read_clip) {
                let fingerprint = match &read {
                    Read::Text(t) => format!("t:{t}"),
                    Read::Files(f) => format!("f:{}", f.join("\n")),
                };
                if fingerprint != last {
                    last = fingerprint;
                    // Password managers mark secrets so that history tools skip them.
                    let source = crate::platform::clipboard_source();
                    if let Ok(mut s) = LAST_SOURCE.lock()
                        && !source.app.is_empty()
                    {
                        s.clone_from(&source.app);
                    }
                    if !is_paused() && !crate::platform::clipboard_is_sensitive() && !is_excluded(&source.app) {
                        let item = match read {
                            Read::Text(t) if !t.trim().is_empty() => Some((ClipKind::Text, t)),
                            Read::Files(f) => Some((ClipKind::Files, f.join("\n"))),
                            _ => None,
                        };
                        if let Some((kind, text)) = item {
                            let item = ClipItem { kind, text, source };
                            if tx.send(item).is_err() {
                                return;
                            }
                            wake();
                        }
                    }
                }
            }
            let _ = wake_rx.recv_timeout(idle);
        }
    });
}

pub fn set_text(text: &str) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_text(text))
        .map_err(|e| e.to_string())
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
            arboard::Clipboard::new()
                .and_then(|mut c| c.set().file_list(&paths))
                .map_err(|e| e.to_string())
        }
    }
}
