use std::ffi::{c_char, c_int};

use super::KeyModifiers;

pub(crate) fn is_modifier_scancode(scancode: u32) -> bool {
    matches!(
        scancode,
        29 | 42 | 54 | 56 | 58 | 69 | 70 | 97 | 100 | 125 | 126
    )
}

#[derive(Default)]
pub(crate) struct FallbackMods {
    bits: u8,
}

impl FallbackMods {
    const LSHIFT: u8 = 1 << 0;
    const RSHIFT: u8 = 1 << 1;
    const LCTRL: u8 = 1 << 2;
    const RCTRL: u8 = 1 << 3;
    const LALT: u8 = 1 << 4;
    const RALT: u8 = 1 << 5;
    const LLOGO: u8 = 1 << 6;
    const RLOGO: u8 = 1 << 7;

    pub(crate) fn update(&mut self, scancode: u32, pressed: bool) {
        let bit = match scancode {
            42 => Self::LSHIFT,
            54 => Self::RSHIFT,
            29 => Self::LCTRL,
            97 => Self::RCTRL,
            56 => Self::LALT,
            100 => Self::RALT,
            125 => Self::LLOGO,
            126 => Self::RLOGO,
            _ => return,
        };
        if pressed {
            self.bits |= bit;
        } else {
            self.bits &= !bit;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.bits = 0;
    }

    pub(crate) fn as_modifiers(&self) -> KeyModifiers {
        KeyModifiers {
            shift: (self.bits & (Self::LSHIFT | Self::RSHIFT)) != 0,
            ctrl: (self.bits & (Self::LCTRL | Self::RCTRL)) != 0,
            alt: (self.bits & (Self::LALT | Self::RALT)) != 0,
            logo: (self.bits & (Self::LLOGO | Self::RLOGO)) != 0,
        }
    }
}

pub(crate) fn filter_control_chars(input: &str) -> Option<String> {
    let cleaned: String = input
        .chars()
        .filter(|&c| c > '\x1f' && c != '\x7f')
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

pub(super) fn read_xkb_utf8(
    mut read_fn: impl FnMut(*mut c_char, usize) -> c_int,
) -> Option<String> {
    let mut stack_buf = [0u8; 64];
    let n = read_fn(stack_buf.as_mut_ptr().cast(), stack_buf.len());
    if n <= 0 {
        return None;
    }
    let len = n.unsigned_abs() as usize;
    let raw = if len < stack_buf.len() {
        std::str::from_utf8(&stack_buf[..len]).ok()?.to_owned()
    } else {
        let mut heap_buf = vec![0u8; len + 1];
        let n2 = read_fn(heap_buf.as_mut_ptr().cast(), heap_buf.len());
        if n2 <= 0 {
            return None;
        }
        let len2 = (n2.unsigned_abs() as usize).min(heap_buf.len());
        std::str::from_utf8(&heap_buf[..len2]).ok()?.to_owned()
    };
    filter_control_chars(&raw)
}

pub(crate) fn fallback_translate(scancode: u32, mods: KeyModifiers) -> (u32, Option<String>) {
    if let Some((normal, shifted)) = qwerty_printable(scancode) {
        let ch = if mods.shift { shifted } else { normal };
        let text = (!mods.ctrl).then(|| ch.to_string());
        return (ch as u32, text);
    }
    let keysym = match scancode {
        1 => 0xff1b,                         // Escape
        14 => 0xff08,                        // BackSpace
        15 => 0xff09,                        // Tab
        28 => 0xff0d,                        // Return
        29 => 0xffe3,                        // Control_L
        42 => 0xffe1,                        // Shift_L
        54 => 0xffe2,                        // Shift_R
        56 => 0xffe9,                        // Alt_L
        58 => 0xffe5,                        // Caps_Lock
        59..=68 => 0xffbe + (scancode - 59), // F1..=F10
        87 => 0xffc8,                        // F11
        88 => 0xffc9,                        // F12
        97 => 0xffe4,                        // Control_R
        100 => 0xffea,                       // Alt_R
        102 => 0xff50,                       // Home
        103 => 0xff52,                       // Up
        104 => 0xff55,                       // Page_Up
        105 => 0xff51,                       // Left
        106 => 0xff53,                       // Right
        107 => 0xff57,                       // End
        108 => 0xff54,                       // Down
        109 => 0xff56,                       // Page_Down
        110 => 0xff63,                       // Insert
        111 => 0xffff,                       // Delete
        125 => 0xffeb,                       // Super_L
        126 => 0xffec,                       // Super_R
        _ => 0,
    };
    (keysym, None)
}

fn qwerty_printable(scancode: u32) -> Option<(char, char)> {
    const ROWS: &[(u32, &[u8], &[u8])] = &[
        (2, b"1234567890-=", b"!@#$%^&*()_+"),
        (16, b"qwertyuiop[]", b"QWERTYUIOP{}"),
        (30, b"asdfghjkl;'`", b"ASDFGHJKL:\"~"),
        (43, b"\\zxcvbnm,./", b"|ZXCVBNM<>?"),
        (57, b" ", b" "),
    ];
    for &(start, normal, shifted) in ROWS {
        if let Some(offset) = scancode.checked_sub(start)
            && let Some(&n) = normal.get(offset as usize)
        {
            return Some((char::from(n), char::from(shifted[offset as usize])));
        }
    }
    None
}
