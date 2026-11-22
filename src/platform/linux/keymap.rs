//! Translation between the engine's Windows virtual-key codes and evdev key codes. The table
//! assumes a Japanese (JIS) keyboard layout, matching the key names in `keys.rs`.

use std::sync::OnceLock;

/// Evdev key codes below this are tracked (`KEY_MAX` is 0x2ff).
pub const CODE_COUNT: usize = 768;

/// (Windows virtual-key code, evdev key code). When several entries share a code or a
/// virtual key, the first one wins for that direction.
#[rustfmt::skip]
const PAIRS: &[(u16, u16)] = &[
    (0x1B, 1), (0x09, 15), (0x14, 58), (0x20, 57), (0x0D, 28), (0x08, 14),
    (0x2D, 110), (0x2E, 111), (0x24, 102), (0x23, 107), (0x21, 104), (0x22, 109),
    (0x25, 105), (0x26, 103), (0x27, 106), (0x28, 108),
    (0xA0, 42), (0xA1, 54), (0xA2, 29), (0xA3, 97), (0xA4, 56), (0xA5, 100),
    (0x5B, 125), (0x5C, 126), (0x5D, 127),
    (0x1D, 94), (0x1C, 92), (0x15, 90), (0xF3, 85), (0xF4, 85),
    (0x2C, 99), (0x91, 70), (0x13, 119), (0x90, 69),
    // F1-F10, F11, F12, F13-F24
    (0x70, 59), (0x71, 60), (0x72, 61), (0x73, 62), (0x74, 63), (0x75, 64), (0x76, 65),
    (0x77, 66), (0x78, 67), (0x79, 68), (0x7A, 87), (0x7B, 88),
    (0x7C, 183), (0x7D, 184), (0x7E, 185), (0x7F, 186), (0x80, 187), (0x81, 188),
    (0x82, 189), (0x83, 190), (0x84, 191), (0x85, 192), (0x86, 193), (0x87, 194),
    // Letters
    (0x41, 30), (0x42, 48), (0x43, 46), (0x44, 32), (0x45, 18), (0x46, 33), (0x47, 34),
    (0x48, 35), (0x49, 23), (0x4A, 36), (0x4B, 37), (0x4C, 38), (0x4D, 50), (0x4E, 49),
    (0x4F, 24), (0x50, 25), (0x51, 16), (0x52, 19), (0x53, 31), (0x54, 20), (0x55, 22),
    (0x56, 47), (0x57, 17), (0x58, 45), (0x59, 21), (0x5A, 44),
    // Digits 0-9
    (0x30, 11), (0x31, 2), (0x32, 3), (0x33, 4), (0x34, 5), (0x35, 6), (0x36, 7), (0x37, 8),
    (0x38, 9), (0x39, 10),
    // Symbols (JIS positions)
    (0xBD, 12), (0xDE, 13), (0xDC, 124), (0xC0, 26), (0xDB, 27), (0xBB, 39), (0xBA, 40),
    (0xDD, 43), (0xBC, 51), (0xBE, 52), (0xBF, 53), (0xE2, 89),
    (0xAD, 113), (0xAE, 114), (0xAF, 115), (0xB0, 163), (0xB1, 165), (0xB3, 164),
    // The engine's mask key (unassigned VK 0xE8), tapped so releasing a lone Alt/Super that
    // was used as a remap modifier does not open a menu or the overview. KEY_UNKNOWN has no
    // keysym, so the tap only breaks the "pressed alone" state.
    (0xE8, 240),
];

struct Maps {
    vk_to_code: [u16; 256],
    code_to_vk: [u16; CODE_COUNT],
}

fn maps() -> &'static Maps {
    static MAPS: OnceLock<Maps> = OnceLock::new();
    MAPS.get_or_init(|| {
        let mut m = Maps { vk_to_code: [0; 256], code_to_vk: [0; CODE_COUNT] };
        for &(vk, code) in PAIRS {
            if m.vk_to_code[vk as usize] == 0 {
                m.vk_to_code[vk as usize] = code;
            }
            if m.code_to_vk[code as usize] == 0 {
                m.code_to_vk[code as usize] = vk;
            }
        }
        m
    })
}

pub fn to_vk(code: u16) -> Option<u16> {
    maps().code_to_vk.get(code as usize).copied().filter(|&v| v != 0)
}

pub fn to_code(vk: u16) -> Option<u16> {
    maps().vk_to_code.get(vk as usize).copied().filter(|&c| c != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_keys_translate_both_ways() {
        for k in crate::keys::KEYS {
            // Eisu and Grave-style keys have no JIS evdev equivalent.
            if k.name == "Eisu" {
                continue;
            }
            let code = to_code(k.vk).unwrap_or_else(|| panic!("{} has no evdev code", k.name));
            assert!((code as usize) < CODE_COUNT);
            // Zenkaku and Hankaku share one physical key; the first name wins on input.
            if k.name != "Hankaku" {
                assert_eq!(to_vk(code), Some(k.vk), "{}", k.name);
            }
        }
    }

    #[test]
    fn mask_key_is_emitted() {
        assert_eq!(to_code(0xE8), Some(240));
    }
}
