#![cfg_attr(not(windows), allow(dead_code))]

//! Key names shared by hotkeys and remapping. Codes are Windows virtual-key codes;
//! other platforms translate them in their own backend.

pub struct KeyDef {
    pub name: &'static str,
    pub vk: u16,
    /// Needs KEYEVENTF_EXTENDEDKEY when injected on Windows.
    pub ext: bool,
}

const fn k(name: &'static str, vk: u16) -> KeyDef {
    KeyDef { name, vk, ext: false }
}
const fn x(name: &'static str, vk: u16) -> KeyDef {
    KeyDef { name, vk, ext: true }
}

pub const KEYS: &[KeyDef] = &[
    k("Esc", 0x1B),
    k("Tab", 0x09),
    k("CapsLock", 0x14),
    k("Space", 0x20),
    k("Enter", 0x0D),
    k("Backspace", 0x08),
    x("Insert", 0x2D),
    x("Delete", 0x2E),
    x("Home", 0x24),
    x("End", 0x23),
    x("PageUp", 0x21),
    x("PageDown", 0x22),
    x("Left", 0x25),
    x("Up", 0x26),
    x("Right", 0x27),
    x("Down", 0x28),
    k("LShift", 0xA0),
    x("RShift", 0xA1),
    k("LCtrl", 0xA2),
    x("RCtrl", 0xA3),
    k("LAlt", 0xA4),
    x("RAlt", 0xA5),
    x("LWin", 0x5B),
    x("RWin", 0x5C),
    x("Apps", 0x5D),
    k("Muhenkan", 0x1D),
    k("Henkan", 0x1C),
    k("Kana", 0x15),
    k("Eisu", 0xF0),
    k("Zenkaku", 0xF3),
    k("Hankaku", 0xF4),
    x("PrintScreen", 0x2C),
    k("ScrollLock", 0x91),
    k("Pause", 0x13),
    x("NumLock", 0x90),
    k("F1", 0x70),
    k("F2", 0x71),
    k("F3", 0x72),
    k("F4", 0x73),
    k("F5", 0x74),
    k("F6", 0x75),
    k("F7", 0x76),
    k("F8", 0x77),
    k("F9", 0x78),
    k("F10", 0x79),
    k("F11", 0x7A),
    k("F12", 0x7B),
    k("F13", 0x7C),
    k("F14", 0x7D),
    k("F15", 0x7E),
    k("F16", 0x7F),
    k("F17", 0x80),
    k("F18", 0x81),
    k("F19", 0x82),
    k("F20", 0x83),
    k("F21", 0x84),
    k("F22", 0x85),
    k("F23", 0x86),
    k("F24", 0x87),
    k("A", 0x41),
    k("B", 0x42),
    k("C", 0x43),
    k("D", 0x44),
    k("E", 0x45),
    k("F", 0x46),
    k("G", 0x47),
    k("H", 0x48),
    k("I", 0x49),
    k("J", 0x4A),
    k("K", 0x4B),
    k("L", 0x4C),
    k("M", 0x4D),
    k("N", 0x4E),
    k("O", 0x4F),
    k("P", 0x50),
    k("Q", 0x51),
    k("R", 0x52),
    k("S", 0x53),
    k("T", 0x54),
    k("U", 0x55),
    k("V", 0x56),
    k("W", 0x57),
    k("X", 0x58),
    k("Y", 0x59),
    k("Z", 0x5A),
    k("0", 0x30),
    k("1", 0x31),
    k("2", 0x32),
    k("3", 0x33),
    k("4", 0x34),
    k("5", 0x35),
    k("6", 0x36),
    k("7", 0x37),
    k("8", 0x38),
    k("9", 0x39),
    k("Minus", 0xBD),
    k("Caret", 0xDE),
    k("Yen", 0xDC),
    k("At", 0xC0),
    k("LBracket", 0xDB),
    k("Semicolon", 0xBB),
    k("Colon", 0xBA),
    k("RBracket", 0xDD),
    k("Comma", 0xBC),
    k("Period", 0xBE),
    k("Slash", 0xBF),
    k("Backslash", 0xE2),
    k("VolumeMute", 0xAD),
    k("VolumeDown", 0xAE),
    k("VolumeUp", 0xAF),
    k("MediaNext", 0xB0),
    k("MediaPrev", 0xB1),
    k("MediaPlayPause", 0xB3),
];

/// Remap target that swallows the key.
pub const DISABLED: &str = "Disabled";

/// Parses a key name (case-insensitive) or a raw code like `0x1D`.
pub fn parse_key(name: &str) -> Option<u16> {
    let name = name.trim();
    if let Some(hex) = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")) {
        return u16::from_str_radix(hex, 16).ok().filter(|v| (1..=0xFE).contains(v));
    }
    KEYS.iter().find(|k| k.name.eq_ignore_ascii_case(name)).map(|k| k.vk)
}

pub fn key_name(vk: u16) -> String {
    KEYS.iter().find(|k| k.vk == vk).map(|k| k.name.to_string()).unwrap_or_else(|| format!("0x{vk:02X}"))
}

pub fn is_extended(vk: u16) -> bool {
    KEYS.iter().any(|k| k.vk == vk && k.ext)
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl Mods {
    pub fn is_empty(&self) -> bool {
        *self == Mods::default()
    }
}

/// A key with optional modifiers and an optional non-modifier prefix key held as a layer,
/// e.g. `Ctrl+Shift+Left` or `Henkan+H`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Combo {
    pub mods: Mods,
    pub prefix: Option<u16>,
    pub key: u16,
}

/// Parses `A+B+C`. The last part is the key; earlier parts are modifiers
/// (Ctrl/Alt/Shift/Win, left/right variants included) or, if `allow_prefix`, one prefix key.
pub fn parse_combo(s: &str, allow_prefix: bool) -> Result<Combo, String> {
    let parts: Vec<&str> = s.split('+').map(str::trim).collect();
    let Some((last, rest)) = parts.split_last().filter(|(l, _)| !l.is_empty()) else {
        return Err(format!("キーがありません: '{s}'"));
    };
    let key = parse_key(last).ok_or_else(|| format!("不明なキー: '{last}'"))?;
    let mut mods = Mods::default();
    let mut prefix = None;
    for part in rest {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "lctrl" | "rctrl" => mods.ctrl = true,
            "alt" | "lalt" | "ralt" => mods.alt = true,
            "shift" | "lshift" | "rshift" => mods.shift = true,
            "win" | "super" | "lwin" | "rwin" => mods.win = true,
            "" => return Err(format!("'+' の位置が不正です: '{s}'")),
            _ => {
                let vk = parse_key(part).ok_or_else(|| format!("不明なキー: '{part}'"))?;
                if !allow_prefix {
                    return Err(format!("'{part}' は修飾キーではありません (Ctrl/Alt/Shift/Win のみ)"));
                }
                if prefix.is_some() {
                    return Err(format!("修飾キー以外の前置キーは1つまでです: '{s}'"));
                }
                if vk == key {
                    return Err(format!("同じキーが2回使われています: '{s}'"));
                }
                prefix = Some(vk);
            }
        }
    }
    Ok(Combo { mods, prefix, key })
}

/// Builds a combo string from keys in the order they were pressed: the last key is the key,
/// earlier modifiers become `Ctrl`/`Alt`/`Shift`/`Win` and anything else a prefix key.
pub fn combo_from_keys(keys: &[u16]) -> String {
    let Some((&last, rest)) = keys.split_last() else {
        return String::new();
    };
    let mut parts: Vec<String> = Vec::new();
    for &vk in rest {
        let name = match vk {
            0xA2 | 0xA3 | 0x11 => "Ctrl".to_string(),
            0xA4 | 0xA5 | 0x12 => "Alt".to_string(),
            0xA0 | 0xA1 | 0x10 => "Shift".to_string(),
            0x5B | 0x5C => "Win".to_string(),
            _ => key_name(vk),
        };
        if !parts.contains(&name) {
            parts.push(name);
        }
    }
    parts.push(key_name(last));
    parts.join("+")
}

/// Parses `Ctrl+Alt+V` style hotkeys.
pub fn parse_hotkey(s: &str) -> Result<(Mods, u16), String> {
    let c = parse_combo(s, false)?;
    if c.mods.is_empty() {
        return Err(format!("修飾キー (Ctrl/Alt/Shift/Win) が必要です: {s}"));
    }
    Ok((c.mods, c.key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys() {
        let (m, k) = parse_hotkey("Ctrl + Alt+v").unwrap();
        assert!(m.ctrl && m.alt && !m.shift);
        assert_eq!(k, 0x56);
        assert!(parse_hotkey("V").is_err());
        assert!(parse_hotkey("Ctrl+Foo").is_err());
        assert!(parse_hotkey("Henkan+H").is_err());
    }

    #[test]
    fn combos() {
        let c = parse_combo("Henkan+H", true).unwrap();
        assert_eq!((c.prefix, c.key), (Some(0x1C), 0x48));
        let c = parse_combo("LCtrl+Shift+Left", false).unwrap();
        assert!(c.mods.ctrl && c.mods.shift && c.prefix.is_none());
        assert_eq!(parse_combo("LCtrl", false).unwrap().key, 0xA2);
        assert!(parse_combo("Henkan+Muhenkan+H", true).is_err());
        assert!(parse_combo("Henkan+", true).is_err());
        assert!(parse_combo("H+H", true).is_err());
        assert_eq!(combo_from_keys(&[0x1C, 0x48]), "Henkan+H");
        assert_eq!(combo_from_keys(&[0xA2, 0xA0, 0x25]), "Ctrl+Shift+Left");
        assert_eq!(combo_from_keys(&[0xA2]), "LCtrl");
    }

    #[test]
    fn keys() {
        assert_eq!(parse_key("capslock"), Some(0x14));
        assert_eq!(parse_key("0x1d"), Some(0x1D));
        assert_eq!(key_name(0x1D), "Muhenkan");
        assert_eq!(key_name(0xE9), "0xE9");
        assert!(is_extended(0x25));
    }
}
