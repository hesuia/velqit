//! Background clipboard watcher.
//!
//! On Windows the platform thread calls [`notify`] on `WM_CLIPBOARDUPDATE`, so changes are picked
//! up immediately; the timeout only guards against a missed notification. Other platforms poll.

use crossbeam_channel::Sender;
use std::sync::OnceLock;
use std::time::Duration;

static WAKE: OnceLock<Sender<()>> = OnceLock::new();

/// Tells the watcher that the clipboard content changed.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn notify() {
    if let Some(tx) = WAKE.get() {
        let _ = tx.try_send(());
    }
}

/// Reads the clipboard text, retrying while another process holds the clipboard open.
fn read_text(clip: &mut arboard::Clipboard) -> Option<String> {
    for _ in 0..5 {
        match clip.get_text() {
            Ok(t) => return Some(t),
            Err(arboard::Error::ClipboardOccupied) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return None,
        }
    }
    None
}

pub fn spawn_watcher(tx: Sender<String>, ctx: eframe::egui::Context) {
    let (wake_tx, wake_rx) = crossbeam_channel::bounded(1);
    let _ = WAKE.set(wake_tx);
    let idle = Duration::from_millis(if cfg!(windows) { 5000 } else { 400 });
    std::thread::spawn(move || {
        let mut clip = None;
        let mut last: Option<String> = None;
        loop {
            if clip.is_none() {
                clip = arboard::Clipboard::new().ok();
            }
            if let Some(text) = clip.as_mut().and_then(read_text)
                && last.as_deref() != Some(text.as_str())
            {
                last = Some(text.clone());
                // Password managers mark secrets so that history tools skip them.
                if !text.trim().is_empty() && !crate::platform::clipboard_is_sensitive() {
                    if tx.send(text).is_err() {
                        return;
                    }
                    ctx.request_repaint();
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
