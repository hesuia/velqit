//! Background clipboard watcher.

use crossbeam_channel::Sender;
use std::time::Duration;

pub fn spawn_watcher(tx: Sender<String>, ctx: eframe::egui::Context) {
    std::thread::spawn(move || {
        let mut clip = None;
        let mut last: Option<String> = None;
        loop {
            std::thread::sleep(Duration::from_millis(400));
            if clip.is_none() {
                clip = arboard::Clipboard::new().ok();
            }
            let Some(c) = clip.as_mut() else { continue };
            let Ok(text) = c.get_text() else { continue };
            if last.as_deref() == Some(text.as_str()) {
                continue;
            }
            last = Some(text.clone());
            // Password managers mark secrets so that history tools skip them.
            if text.trim().is_empty() || crate::platform::clipboard_is_sensitive() {
                continue;
            }
            if tx.send(text).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    });
}

pub fn set_text(text: &str) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_text(text))
        .map_err(|e| e.to_string())
}
