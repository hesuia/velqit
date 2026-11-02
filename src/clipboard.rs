//! Background clipboard watcher (text, images, copied files) and clipboard writers.
//!
//! On Windows the platform thread calls [`notify`] on `WM_CLIPBOARDUPDATE`, so changes are picked
//! up immediately; the timeout only guards against a missed notification. Other platforms poll.

use crate::model::{ClipEntry, ClipKind, Data, Settings};
use crossbeam_channel::Sender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::Duration;

static WAKE: OnceLock<Sender<()>> = OnceLock::new();
static RECORD_IMAGES: AtomicBool = AtomicBool::new(true);
static RECORD_FILES: AtomicBool = AtomicBool::new(true);
static EXCLUDED: RwLock<Vec<String>> = RwLock::new(Vec::new());
static LAST_SOURCE: Mutex<String> = Mutex::new(String::new());

/// Images above this many pixels are not recorded.
const MAX_PIXELS: usize = 40_000_000;

/// Something new on the clipboard, ready to be added to the history.
pub enum ClipItem {
    Text(String),
    /// Already saved as `<name>` in [`Data::images_dir`].
    Image { name: String, w: usize, h: usize },
    Files(Vec<String>),
}

/// Tells the watcher that the clipboard content changed.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn notify() {
    if let Some(tx) = WAKE.get() {
        let _ = tx.try_send(());
    }
}

/// Pushes the recording-related settings to the watcher thread.
pub fn configure(s: &Settings) {
    RECORD_IMAGES.store(s.record_images, Ordering::Relaxed);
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
    Image(arboard::ImageData<'static>),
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

/// Reads the richest supported content: files, then text, then an image.
fn read_clip(clip: &mut arboard::Clipboard) -> Option<Read> {
    if RECORD_FILES.load(Ordering::Relaxed)
        && let Some(files) = retry(|| clip.get().file_list())
    {
        let files: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
        if !files.is_empty() {
            return Some(Read::Files(files));
        }
    }
    if let Some(t) = retry(|| clip.get_text()) {
        return Some(Read::Text(t));
    }
    if RECORD_IMAGES.load(Ordering::Relaxed) {
        return retry(|| clip.get_image()).map(Read::Image);
    }
    None
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// Saves the image as `<hash>.png` and returns its file name.
fn store_image(img: &arboard::ImageData<'_>, hash: u64) -> Option<String> {
    let name = format!("{hash:016x}.png");
    let dir = Data::images_dir();
    let path = dir.join(&name);
    if path.exists() {
        return Some(name);
    }
    std::fs::create_dir_all(&dir).ok()?;
    let rgba = image::RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.to_vec())?;
    let tmp = dir.join(format!("{name}.tmp"));
    rgba.save_with_format(&tmp, image::ImageFormat::Png).ok()?;
    std::fs::rename(tmp, path).ok()?;
    Some(name)
}

pub fn spawn_watcher(tx: Sender<ClipItem>, ctx: eframe::egui::Context) {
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
                let (fingerprint, hash) = match &read {
                    Read::Text(t) => (format!("t:{t}"), 0),
                    Read::Files(f) => (format!("f:{}", f.join("\n")), 0),
                    Read::Image(i) => {
                        let h = fnv1a(&i.bytes) ^ ((i.width as u64) << 40) ^ ((i.height as u64) << 20);
                        (format!("i:{h:x}"), h)
                    }
                };
                if fingerprint != last {
                    last = fingerprint;
                    // Password managers mark secrets so that history tools skip them.
                    let source = crate::platform::clipboard_source_exe().unwrap_or_default();
                    if let Ok(mut s) = LAST_SOURCE.lock()
                        && !source.is_empty()
                    {
                        s.clone_from(&source);
                    }
                    if !crate::platform::clipboard_is_sensitive() && !is_excluded(&source) {
                        let item = match read {
                            Read::Text(t) if !t.trim().is_empty() => Some(ClipItem::Text(t)),
                            Read::Files(f) => Some(ClipItem::Files(f)),
                            Read::Image(i) if i.width * i.height <= MAX_PIXELS => {
                                store_image(&i, hash).map(|name| ClipItem::Image { name, w: i.width, h: i.height })
                            }
                            _ => None,
                        };
                        if let Some(item) = item {
                            if tx.send(item).is_err() {
                                return;
                            }
                            ctx.request_repaint();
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
        ClipKind::Image => {
            let name = e.image.as_deref().ok_or("画像ファイルがありません")?;
            let img = image::open(Data::images_dir().join(name)).map_err(|e| e.to_string())?.into_rgba8();
            let data = arboard::ImageData {
                width: img.width() as usize,
                height: img.height() as usize,
                bytes: img.into_raw().into(),
            };
            arboard::Clipboard::new().and_then(|mut c| c.set_image(data)).map_err(|e| e.to_string())
        }
    }
}

/// Small preview of a stored image for the history list.
pub fn load_thumbnail(name: &str) -> Option<eframe::egui::ColorImage> {
    let img = image::open(Data::images_dir().join(name)).ok()?.thumbnail(160, 80).into_rgba8();
    Some(eframe::egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()))
}
