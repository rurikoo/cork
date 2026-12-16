pub(super) const SCANCODE_ESC: u32 = 1;
pub(super) const SCANCODE_BACKSPACE: u32 = 14;
pub(super) const SCANCODE_ENTER: u32 = 28;
pub(super) const SCANCODE_KPENTER: u32 = 96;
pub(super) const SCANCODE_HOME: u32 = 102;
pub(super) const SCANCODE_LEFT: u32 = 105;
pub(super) const SCANCODE_RIGHT: u32 = 106;
pub(super) const SCANCODE_END: u32 = 107;
pub(super) const SCANCODE_DELETE: u32 = 111;

/// map a Linux evdev scancode (`<linux/input-event-codes.h>`) to an Android `AKEYCODE_*`
pub(super) fn evdev_to_android_keycode(scancode: u32) -> Option<i32> {
    let keycode = match scancode {
        // whitespace and editing
        1 => 111,   // KEY_ESC -> AKEYCODE_ESCAPE
        14 => 67,   // KEY_BACKSPACE -> AKEYCODE_DEL
        15 => 61,   // KEY_TAB -> AKEYCODE_TAB
        28 => 66,   // KEY_ENTER -> AKEYCODE_ENTER
        57 => 62,   // KEY_SPACE -> AKEYCODE_SPACE
        110 => 124, // KEY_INSERT -> AKEYCODE_INSERT
        111 => 112, // KEY_DELETE -> AKEYCODE_FORWARD_DEL

        // digits 0-9
        11 => 7,  // KEY_0 -> AKEYCODE_0
        2 => 8,   // KEY_1 -> AKEYCODE_1
        3 => 9,   // KEY_2 -> AKEYCODE_2
        4 => 10,  // KEY_3 -> AKEYCODE_3
        5 => 11,  // KEY_4 -> AKEYCODE_4
        6 => 12,  // KEY_5 -> AKEYCODE_5
        7 => 13,  // KEY_6 -> AKEYCODE_6
        8 => 14,  // KEY_7 -> AKEYCODE_7
        9 => 15,  // KEY_8 -> AKEYCODE_8
        10 => 16, // KEY_9 -> AKEYCODE_9

        // letters A-Z
        30 => 29, // KEY_A -> AKEYCODE_A
        48 => 30, // KEY_B -> AKEYCODE_B
        46 => 31, // KEY_C -> AKEYCODE_C
        32 => 32, // KEY_D -> AKEYCODE_D
        18 => 33, // KEY_E -> AKEYCODE_E
        33 => 34, // KEY_F -> AKEYCODE_F
        34 => 35, // KEY_G -> AKEYCODE_G
        35 => 36, // KEY_H -> AKEYCODE_H
        23 => 37, // KEY_I -> AKEYCODE_I
        36 => 38, // KEY_J -> AKEYCODE_J
        37 => 39, // KEY_K -> AKEYCODE_K
        38 => 40, // KEY_L -> AKEYCODE_L
        50 => 41, // KEY_M -> AKEYCODE_M
        49 => 42, // KEY_N -> AKEYCODE_N
        24 => 43, // KEY_O -> AKEYCODE_O
        25 => 44, // KEY_P -> AKEYCODE_P
        16 => 45, // KEY_Q -> AKEYCODE_Q
        19 => 46, // KEY_R -> AKEYCODE_R
        31 => 47, // KEY_S -> AKEYCODE_S
        20 => 48, // KEY_T -> AKEYCODE_T
        22 => 49, // KEY_U -> AKEYCODE_U
        47 => 50, // KEY_V -> AKEYCODE_V
        17 => 51, // KEY_W -> AKEYCODE_W
        45 => 52, // KEY_X -> AKEYCODE_X
        21 => 53, // KEY_Y -> AKEYCODE_Y
        44 => 54, // KEY_Z -> AKEYCODE_Z

        // punctuation
        12 => 69, // KEY_MINUS -> AKEYCODE_MINUS
        13 => 70, // KEY_EQUAL -> AKEYCODE_EQUALS
        26 => 71, // KEY_LEFTBRACE -> AKEYCODE_LEFT_BRACKET
        27 => 72, // KEY_RIGHTBRACE -> AKEYCODE_RIGHT_BRACKET
        39 => 74, // KEY_SEMICOLON -> AKEYCODE_SEMICOLON
        40 => 75, // KEY_APOSTROPHE -> AKEYCODE_APOSTROPHE
        41 => 68, // KEY_GRAVE -> AKEYCODE_GRAVE
        43 => 73, // KEY_BACKSLASH -> AKEYCODE_BACKSLASH
        51 => 55, // KEY_COMMA -> AKEYCODE_COMMA
        52 => 56, // KEY_DOT -> AKEYCODE_PERIOD
        53 => 76, // KEY_SLASH -> AKEYCODE_SLASH

        // modifiers and locks
        29 => 113,  // KEY_LEFTCTRL -> AKEYCODE_CTRL_LEFT
        42 => 59,   // KEY_LEFTSHIFT -> AKEYCODE_SHIFT_LEFT
        54 => 60,   // KEY_RIGHTSHIFT -> AKEYCODE_SHIFT_RIGHT
        56 => 57,   // KEY_LEFTALT -> AKEYCODE_ALT_LEFT
        58 => 115,  // KEY_CAPSLOCK -> AKEYCODE_CAPS_LOCK
        69 => 143,  // KEY_NUMLOCK -> AKEYCODE_NUM_LOCK
        70 => 116,  // KEY_SCROLLLOCK -> AKEYCODE_SCROLL_LOCK
        97 => 114,  // KEY_RIGHTCTRL -> AKEYCODE_CTRL_RIGHT
        100 => 58,  // KEY_RIGHTALT -> AKEYCODE_ALT_RIGHT
        125 => 117, // KEY_LEFTMETA -> AKEYCODE_META_LEFT
        126 => 118, // KEY_RIGHTMETA -> AKEYCODE_META_RIGHT

        // arrows and navigation
        99 => 120,  // KEY_SYSRQ -> AKEYCODE_SYSRQ
        102 => 122, // KEY_HOME -> AKEYCODE_MOVE_HOME
        103 => 19,  // KEY_UP -> AKEYCODE_DPAD_UP
        104 => 92,  // KEY_PAGEUP -> AKEYCODE_PAGE_UP
        105 => 21,  // KEY_LEFT -> AKEYCODE_DPAD_LEFT
        106 => 22,  // KEY_RIGHT -> AKEYCODE_DPAD_RIGHT
        107 => 123, // KEY_END -> AKEYCODE_MOVE_END
        108 => 20,  // KEY_DOWN -> AKEYCODE_DPAD_DOWN
        109 => 93,  // KEY_PAGEDOWN -> AKEYCODE_PAGE_DOWN
        119 => 121, // KEY_PAUSE -> AKEYCODE_BREAK
        139 => 82,  // KEY_MENU -> AKEYCODE_MENU

        // function keys
        59 => 131, // KEY_F1 -> AKEYCODE_F1
        60 => 132, // KEY_F2 -> AKEYCODE_F2
        61 => 133, // KEY_F3 -> AKEYCODE_F3
        62 => 134, // KEY_F4 -> AKEYCODE_F4
        63 => 135, // KEY_F5 -> AKEYCODE_F5
        64 => 136, // KEY_F6 -> AKEYCODE_F6
        65 => 137, // KEY_F7 -> AKEYCODE_F7
        66 => 138, // KEY_F8 -> AKEYCODE_F8
        67 => 139, // KEY_F9 -> AKEYCODE_F9
        68 => 140, // KEY_F10 -> AKEYCODE_F10
        87 => 141, // KEY_F11 -> AKEYCODE_F11
        88 => 142, // KEY_F12 -> AKEYCODE_F12

        // numpad
        55 => 155,  // KEY_KPASTERISK -> AKEYCODE_NUMPAD_MULTIPLY
        71 => 151,  // KEY_KP7 -> AKEYCODE_NUMPAD_7
        72 => 152,  // KEY_KP8 -> AKEYCODE_NUMPAD_8
        73 => 153,  // KEY_KP9 -> AKEYCODE_NUMPAD_9
        74 => 156,  // KEY_KPMINUS -> AKEYCODE_NUMPAD_SUBTRACT
        75 => 148,  // KEY_KP4 -> AKEYCODE_NUMPAD_4
        76 => 149,  // KEY_KP5 -> AKEYCODE_NUMPAD_5
        77 => 150,  // KEY_KP6 -> AKEYCODE_NUMPAD_6
        78 => 157,  // KEY_KPPLUS -> AKEYCODE_NUMPAD_ADD
        79 => 145,  // KEY_KP1 -> AKEYCODE_NUMPAD_1
        80 => 146,  // KEY_KP2 -> AKEYCODE_NUMPAD_2
        81 => 147,  // KEY_KP3 -> AKEYCODE_NUMPAD_3
        82 => 144,  // KEY_KP0 -> AKEYCODE_NUMPAD_0
        83 => 158,  // KEY_KPDOT -> AKEYCODE_NUMPAD_DOT
        96 => 160,  // KEY_KPENTER -> AKEYCODE_NUMPAD_ENTER
        98 => 154,  // KEY_KPSLASH -> AKEYCODE_NUMPAD_DIVIDE
        117 => 161, // KEY_KPEQUAL -> AKEYCODE_NUMPAD_EQUALS

        _ => return None,
    };
    Some(keycode)
}
