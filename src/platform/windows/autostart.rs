//! Start at login through the per-user registry `Run` key.

use windows::Win32::Foundation::*;
use windows::core::{PCWSTR, w};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("velqit");

/// True if velqit is registered to start at login.
pub fn autostart_enabled() -> bool {
    use windows::Win32::System::Registry::*;
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, KEY_READ, &mut key).is_err() {
            return false;
        }
        let found = RegQueryValueExW(key, RUN_VALUE, None, None, None, None).is_ok();
        let _ = RegCloseKey(key);
        found
    }
}

/// Adds or removes the per-user `Run` entry that starts velqit hidden at login.
pub fn set_autostart(enable: bool) -> Result<(), String> {
    use windows::Win32::System::Registry::*;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    unsafe {
        let mut key = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, KEY_SET_VALUE, &mut key)
            .ok()
            .map_err(|e| e.to_string())?;
        let result = if enable {
            let cmd = format!("\"{}\" --hidden", exe.display());
            let bytes: Vec<u8> = cmd.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            RegSetValueExW(key, RUN_VALUE, None, REG_SZ, Some(&bytes)).ok()
        } else {
            match RegDeleteValueW(key, RUN_VALUE) {
                e if e == ERROR_FILE_NOT_FOUND => Ok(()),
                e => e.ok(),
            }
        };
        let _ = RegCloseKey(key);
        result.map_err(|e| e.to_string())
    }
}
