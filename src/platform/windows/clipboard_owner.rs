//! Who owns the clipboard, and whether its content should stay out of the history.

use super::window::{foreground_window, window_pid, window_title};
use crate::model::Source;
use windows::Win32::System::DataExchange::{GetClipboardOwner, IsClipboardFormatAvailable, RegisterClipboardFormatW};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::{Owned, PWSTR, w};

/// True if the current clipboard content asked to be excluded from history (e.g. passwords).
pub fn clipboard_is_sensitive() -> bool {
    // SAFETY: the format name is a static NUL-terminated string.
    let fmt = unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    // SAFETY: only queries the clipboard; any format id is accepted.
    fmt != 0 && unsafe { IsClipboardFormatAvailable(fmt) }.is_ok()
}

/// The app that put the current content on the clipboard, and its window title.
///
/// The clipboard owner is usually a hidden window, so the title comes from the foreground
/// window when it belongs to the same process. Without an owner, the foreground window is used.
pub fn clipboard_source() -> Source {
    let fg = foreground_window();
    let fg_pid = window_pid(fg);
    // SAFETY: no arguments; returns a window handle or an error.
    let owner_pid = unsafe { GetClipboardOwner() }.ok().map(window_pid).filter(|&p| p != 0);
    let Some(pid) = owner_pid.or((fg_pid != 0).then_some(fg_pid)) else {
        return Source::default();
    };
    let title = if pid == fg_pid { window_title(fg) } else { String::new() };
    Source { app: process_exe(pid).unwrap_or_default(), title }
}

/// Executable name (lower case) of a process.
fn process_exe(pid: u32) -> Option<String> {
    // SAFETY: plain call; the returned handle is owned by us and closed once, by `Owned`.
    let process = unsafe { Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?) };
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` is writable for `len` UTF-16 units, and `len` receives the length written.
    unsafe { QueryFullProcessImageNameW(*process, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    let path = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
    path.rsplit(['\\', '/']).next().map(str::to_lowercase)
}
