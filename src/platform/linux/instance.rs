//! Single instance and launch requests. The first velqit binds an abstract Unix socket (per
//! user, gone with the process, so no stale file); a later launch connects to it, passes on
//! what it was asked to do and exits. With no global hotkeys yet, this is how the window is
//! opened: run `velqit` again, or bind `velqit --action clipboard|snippets|new-note` to a
//! shortcut in the desktop environment.

use super::super::{Event, HotkeyAction, Waker};
use crossbeam_channel::Sender;
use std::io::{Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::sync::Mutex;

/// The listener of the first instance and the request it was started with, kept until
/// [`serve`] takes them over.
static PENDING: Mutex<Option<(UnixListener, Option<Event>)>> = Mutex::new(None);

fn address() -> std::io::Result<SocketAddr> {
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    SocketAddr::from_abstract_name(format!("velqit-{uid}"))
}

/// The request in this launch's arguments: `--action NAME`, otherwise "open".
fn requested() -> String {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == "--action").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "open".into())
}

fn to_event(request: &str) -> Option<Event> {
    match request.trim() {
        "open" => Some(Event::TrayOpen),
        "clipboard" => Some(Event::Hotkey(HotkeyAction::Clipboard)),
        "snippets" => Some(Event::Hotkey(HotkeyAction::Snippets)),
        "new-note" => Some(Event::Hotkey(HotkeyAction::NewNote)),
        _ => None,
    }
}

/// True for the first instance. A later one hands its request to the first and returns false.
pub fn ensure_single_instance() -> bool {
    let request = requested();
    let Ok(addr) = address() else { return true };
    match UnixListener::bind_addr(&addr) {
        Ok(listener) => {
            // A plain start stays hidden; only an explicit `--action` opens something.
            let first = (request != "open").then(|| to_event(&request)).flatten();
            *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some((listener, first));
            true
        }
        Err(_) => {
            if let Ok(mut stream) = UnixStream::connect_addr(&addr) {
                let _ = stream.write_all(request.as_bytes());
                return false;
            }
            // Bound but nobody answers (should not happen with abstract sockets): run anyway.
            true
        }
    }
}

/// Emits the startup request and serves later launches on a background thread.
pub fn serve(tx: Sender<Event>, wake: Waker) {
    let Some((listener, first)) = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let emit = move |ev| {
        if tx.send(ev).is_ok() {
            wake();
        }
    };
    if let Some(ev) = first {
        emit(ev);
    }
    let _ = std::thread::Builder::new().name("velqit-instance".into()).spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = Vec::new();
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(200)));
            // Requests are a few bytes; the cap keeps a misbehaving client from growing the buffer.
            let _ = (&mut stream).take(64).read_to_end(&mut buf);
            if let Some(ev) = to_event(&String::from_utf8_lossy(&buf)) {
                emit(ev);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_map_to_events() {
        assert!(matches!(to_event("open"), Some(Event::TrayOpen)));
        assert!(matches!(to_event("clipboard\n"), Some(Event::Hotkey(HotkeyAction::Clipboard))));
        assert!(matches!(to_event("new-note"), Some(Event::Hotkey(HotkeyAction::NewNote))));
        assert!(to_event("bogus").is_none());
    }
}
