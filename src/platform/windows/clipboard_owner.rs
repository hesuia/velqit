//! Who owns the clipboard, and whether its content should stay out of the history.

use crate::model::Source;
use super::window::{window_pid, window_title};
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// True if the current clipboard content asked to be excluded from history (e.g. passwords).
pub fn clipboard_is_sensitive() -> bool {
    unsafe {
        use windows::Win32::System::DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW};
        let fmt = RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
        fmt != 0 && IsClipboardFormatAvailable(fmt).is_ok()
    }
}

/// The app that put the current content on the clipboard, and its window title.
///
/// The clipboard owner is usually a hidden window, so the title comes from the foreground
/// window when it belongs to the same process. Without an owner, the foreground window is used.
pub fn clipboard_source() -> Source {
    use windows::Win32::System::DataExchange::GetClipboardOwner;
    unsafe {
        let fg = GetForegroundWindow();
        let fg_pid = window_pid(fg);
        let owner_pid = GetClipboardOwner().ok().map(window_pid).filter(|&p| p != 0);
        let Some(pid) = owner_pid.or((fg_pid != 0).then_some(fg_pid)) else {
            return Source::default();
        };
        let title = if pid == fg_pid { window_title(fg) } else { String::new() };
        Source { app: process_exe(pid).unwrap_or_default(), title }
    }
}

/// Executable name (lower case) of a process.
fn process_exe(pid: u32) -> Option<String> {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows::core::PWSTR;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(process, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        r.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/']).next().map(str::to_lowercase)
    }
}
