//! Start at login through an XDG autostart entry (`~/.config/autostart/velqit.desktop`).

use std::path::PathBuf;

fn entry_path() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.config_dir().join("autostart").join("velqit.desktop"))
}

/// True if velqit is registered to start at login.
pub fn autostart_enabled() -> bool {
    entry_path().is_some_and(|p| p.is_file())
}

/// Desktop Entry `Exec` quoting: the path in double quotes with `"`, `` ` ``, `$` and `\\` escaped
/// and `%` doubled (field codes); then the general string escaping doubles every backslash.
fn quote_exec(path: &str) -> String {
    let mut arg = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                arg.push('\\');
                arg.push(c);
            }
            '%' => arg.push_str("%%"),
            _ => arg.push(c),
        }
    }
    arg.push('"');
    arg.replace('\\', "\\\\")
}

/// Writes or removes the autostart entry (a plain start never opens a window by itself).
pub fn set_autostart(enable: bool) -> Result<(), String> {
    let path = entry_path().ok_or("ホームディレクトリが見つかりません")?;
    if !enable {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=velqit\nExec={}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        quote_exec(&exe.to_string_lossy())
    );
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, entry).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_quoting() {
        assert_eq!(quote_exec("/opt/velqit/velqit"), "\"/opt/velqit/velqit\"");
        assert_eq!(quote_exec("/a b/$x\"%"), r#""/a b/\\$x\\"%%""#);
        assert_eq!(quote_exec("/a\\b"), r#""/a\\\\b""#);
    }
}
