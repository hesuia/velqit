//! Start at login through the per-user registry `Run` key.

use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;
use windows::core::{Owned, PCWSTR, w};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("velqit");

/// Opens the per-user `Run` key; it is closed when the returned handle drops.
fn open_run_key(access: REG_SAM_FLAGS) -> windows::core::Result<Owned<HKEY>> {
    let mut key = HKEY::default();
    // SAFETY: `RUN_KEY` is a static NUL-terminated string and `key` is a valid out-pointer.
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, access, &mut key) }.ok()?;
    // SAFETY: the key was just opened by us and is closed exactly once, by `Owned`.
    Ok(unsafe { Owned::new(key) })
}

/// True if velqit is registered to start at login.
pub fn autostart_enabled() -> bool {
    let Ok(key) = open_run_key(KEY_READ) else { return false };
    // SAFETY: `key` is an open key; no output buffers are passed.
    unsafe { RegQueryValueExW(*key, RUN_VALUE, None, None, None, None) }.is_ok()
}

/// Adds or removes the per-user `Run` entry that starts velqit at login (it never opens a window by itself).
pub fn set_autostart(enable: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let key = open_run_key(KEY_SET_VALUE).map_err(|e| e.to_string())?;
    let result = if enable {
        let cmd = format!("\"{}\"", exe.display());
        let bytes: Vec<u8> = cmd.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        // SAFETY: `key` is open for writing and `bytes` is a NUL-terminated UTF-16 string, as REG_SZ requires.
        unsafe { RegSetValueExW(*key, RUN_VALUE, None, REG_SZ, Some(&bytes)) }.ok()
    } else {
        // SAFETY: `key` is open for writing.
        match unsafe { RegDeleteValueW(*key, RUN_VALUE) } {
            e if e == ERROR_FILE_NOT_FOUND => Ok(()),
            e => e.ok(),
        }
    };
    result.map_err(|e| e.to_string())
}
