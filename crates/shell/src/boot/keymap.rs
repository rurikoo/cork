pub(super) const SCANCODE_ESC: u32 = 1;
pub(super) const SCANCODE_BACKSPACE: u32 = 14;
pub(super) const SCANCODE_ENTER: u32 = 28;
pub(super) const SCANCODE_KPENTER: u32 = 96;
pub(super) const SCANCODE_HOME: u32 = 102;
pub(super) const SCANCODE_LEFT: u32 = 105;
pub(super) const SCANCODE_RIGHT: u32 = 106;
pub(super) const SCANCODE_END: u32 = 107;
pub(super) const SCANCODE_DELETE: u32 = 111;

const AKEYCODE_A: u8 = 29;
const TABLE_LEN: usize = 140;

const LETTER_ROWS: &[(usize, &[u8])] = &[(16, b"qwertyuiop"), (30, b"asdfghjkl"), (44, b"zxcvbnm")];

// (evdev_start, android_start, count)
const LINEAR_RANGES: &[(usize, u8, usize)] = &[
    (2, 8, 9),     // 1..=9
    (12, 69, 2),   // Minus, Equal
    (26, 71, 2),   // LeftBracket, RightBracket
    (39, 74, 2),   // Semicolon, Apostrophe
    (51, 55, 2),   // Comma, Period
    (59, 131, 10), // F1..=F10
    (71, 151, 3),  // KP7..=KP9
    (75, 148, 3),  // KP4..=KP6
    (79, 145, 3),  // KP1..=KP3
    (87, 141, 2),  // F11..=F12
    (105, 21, 2),  // Left, Right
    (125, 117, 2), // LeftMeta, RightMeta
];

const DISCRETE_KEYS: &[(usize, u8)] = &[
    (1, 111),   // Esc
    (11, 7),    // 0
    (14, 67),   // Backspace
    (15, 61),   // Tab
    (28, 66),   // Enter
    (29, 113),  // LeftCtrl
    (41, 68),   // Grave
    (42, 59),   // LeftShift
    (43, 73),   // Backslash
    (53, 76),   // Slash
    (54, 60),   // RightShift
    (55, 155),  // KPMultiply
    (56, 57),   // LeftAlt
    (57, 62),   // Space
    (58, 115),  // CapsLock
    (69, 143),  // NumLock
    (70, 116),  // ScrollLock
    (74, 156),  // KPSubtract
    (78, 157),  // KPAdd
    (82, 144),  // KP0
    (83, 158),  // KPDot
    (96, 160),  // KPEnter
    (97, 114),  // RightCtrl
    (98, 154),  // KPDivide
    (99, 120),  // SysRq
    (100, 58),  // RightAlt
    (102, 122), // Home
    (103, 19),  // Up
    (104, 92),  // PageUp
    (107, 123), // End
    (108, 20),  // Down
    (109, 93),  // PageDown
    (110, 124), // Insert
    (111, 112), // Delete
    (117, 161), // KPEqual
    (119, 121), // Pause
    (139, 82),  // Menu
];

const fn build_table() -> [u8; TABLE_LEN] {
    let mut table = [0u8; TABLE_LEN];

    let mut r = 0;
    while r < LETTER_ROWS.len() {
        let (start, row) = LETTER_ROWS[r];
        let mut i = 0;
        while i < row.len() {
            let sc = start + i;
            assert!(table[sc] == 0, "duplicate scancode in LETTER_ROWS");
            table[sc] = AKEYCODE_A + (row[i] - b'a');
            i += 1;
        }
        r += 1;
    }

    let mut i = 0;
    while i < LINEAR_RANGES.len() {
        let (sc_start, ak_start, len) = LINEAR_RANGES[i];
        let mut j = 0;
        while j < len {
            let sc = sc_start + j;
            assert!(table[sc] == 0, "duplicate scancode in LINEAR_RANGES");
            table[sc] = ak_start + j as u8;
            j += 1;
        }
        i += 1;
    }

    let mut k = 0;
    while k < DISCRETE_KEYS.len() {
        let (sc, ak) = DISCRETE_KEYS[k];
        assert!(table[sc] == 0, "duplicate scancode in DISCRETE_KEYS");
        table[sc] = ak;
        k += 1;
    }

    table
}

const EVDEV_TO_ANDROID: [u8; TABLE_LEN] = build_table();

/// map a Linux evdev scancode (`<linux/input-event-codes.h>`) to an Android `AKEYCODE_*`
pub(super) fn evdev_to_android_keycode(scancode: u32) -> Option<i32> {
    let code = *EVDEV_TO_ANDROID.get(scancode as usize)?;
    (code != 0).then_some(i32::from(code))
}
