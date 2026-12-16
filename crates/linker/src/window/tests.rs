use std::io::Write;
use std::os::fd::{FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use wayland_client::protocol::wl_keyboard::KeymapFormat;

use super::input::{
    BTN_EXTRA, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, BTN_SIDE, InputState, PendingPointerFrame,
    map_linux_button,
};
use super::repeat::KeyRepeatState;
use super::xkb::{XkbState, is_libxkbcommon_loaded};
use super::xkb_fallback::{filter_control_chars, is_modifier_scancode};
use super::{KeyModifiers, MouseButton, WindowEvent};

#[test]
fn xkb_fallback_translates_normal_shifted_and_control_keys() {
    let mut xkb = XkbState::new();

    assert_eq!(xkb.translate_key(30), ('a' as u32, Some("a".to_string())));
    assert_eq!(xkb.translate_key(2), ('1' as u32, Some("1".to_string())));
    assert_eq!(xkb.translate_key(57), (' ' as u32, Some(" ".to_string())));

    // enter, backspace, tab, escape produce keysyms with no text
    assert_eq!(xkb.translate_key(28), (0xff0d, None));
    assert_eq!(xkb.translate_key(14), (0xff08, None));
    assert_eq!(xkb.translate_key(15), (0xff09, None));
    assert_eq!(xkb.translate_key(1), (0xff1b, None));

    // shift transforms printable output
    xkb.update_fallback_modifier(42, true);
    assert!(xkb.modifiers().shift);
    assert_eq!(xkb.translate_key(30), ('A' as u32, Some("A".to_string())));
    assert_eq!(xkb.translate_key(2), ('!' as u32, Some("!".to_string())));
    assert_eq!(xkb.translate_key(53), ('?' as u32, Some("?".to_string())));

    // holding both shifts keeps shift active until both release
    xkb.update_fallback_modifier(54, true);
    xkb.update_fallback_modifier(42, false);
    assert!(xkb.modifiers().shift);
    xkb.update_fallback_modifier(54, false);
    assert!(!xkb.modifiers().shift);

    // ctrl suppresses text output (e.g. Ctrl+C)
    xkb.update_fallback_modifier(29, true);
    assert!(xkb.modifiers().ctrl);
    assert_eq!(xkb.translate_key(46), ('c' as u32, None));

    xkb.clear_fallback_modifiers();
    assert_eq!(xkb.modifiers(), KeyModifiers::default());
}

#[test]
fn xkb_control_char_filter_and_modifier_detection() {
    assert_eq!(filter_control_chars("\r"), None);
    assert_eq!(filter_control_chars("\x08"), None);
    assert_eq!(filter_control_chars("\t"), None);
    assert_eq!(filter_control_chars("\x1b"), None);
    assert_eq!(filter_control_chars("\x03"), None);
    assert_eq!(filter_control_chars("\x7f"), None);
    assert_eq!(filter_control_chars("a"), Some("a".to_string()));
    assert_eq!(filter_control_chars("é"), Some("é".to_string()));

    for sc in [29, 42, 54, 56, 58, 69, 70, 97, 100, 125, 126] {
        assert!(is_modifier_scancode(sc), "expected modifier scancode {sc}");
    }
    for sc in [1, 14, 28, 30, 57, 103, 105] {
        assert!(!is_modifier_scancode(sc), "unexpected modifier {sc}");
    }
}

#[test]
fn xkb_dynamic_load_and_keymap_fd_when_available() {
    if !is_libxkbcommon_loaded() {
        return;
    }
    let keymap = concat!(
        "xkb_keymap {\n",
        "  xkb_keycodes { <AC01> = 38; <RTRN> = 36; <LFSH> = 50; };\n",
        "  xkb_types {\n",
        "    type \"TWO_LEVEL\" {\n",
        "      modifiers = Shift;\n",
        "      map[Shift] = Level2;\n",
        "      level_name[Level1] = \"Base\";\n",
        "      level_name[Level2] = \"Shift\";\n",
        "    };\n",
        "  };\n",
        "  xkb_compatibility { interpret Any + AnyOf(all) { action = NoAction(); }; };\n",
        "  xkb_symbols {\n",
        "    key <AC01> { type = \"TWO_LEVEL\", [ eacute, Eacute ] };\n",
        "    key <RTRN> { [ Return ] };\n",
        "    key <LFSH> { [ Shift_L ] };\n",
        "    modifier_map Shift { <LFSH> };\n",
        "  };\n",
        "};\n\0",
    );

    let raw_fd = unsafe { libc::memfd_create(c"cork-xkb-test".as_ptr(), libc::MFD_CLOEXEC) };
    assert!(raw_fd >= 0);
    let mut file = unsafe { std::fs::File::from_raw_fd(raw_fd) };
    file.write_all(keymap.as_bytes()).unwrap();
    let fd: OwnedFd = file.into();

    let mut xkb = XkbState::new();
    xkb.load_keymap_fd(fd, keymap.len() as u32, KeymapFormat::XkbV1);
    assert_eq!(xkb.translate_key(30), (0x00e9, Some("é".to_string())));
    assert_eq!(xkb.translate_key(28), (0xff0d, None));

    // Shift bit is 1 << 0 in standard XKB core modifier mask
    xkb.update_modifiers(1, 0, 0, 0);
    assert!(xkb.modifiers().shift);
    assert_eq!(xkb.translate_key(30), (0x00c9, Some("É".to_string())));
}

#[test]
fn key_repeat_state_machine_transitions() {
    let t0 = Instant::now();
    let mut repeat = KeyRepeatState::Idle;

    // rate == 0 disables repeat
    repeat.on_key_press(30, t0, 0, 400);
    assert_eq!(repeat, KeyRepeatState::Idle);
    assert_eq!(repeat.next_timeout(t0), None);

    // modifier scancodes do not repeat
    repeat.on_key_press(42, t0, 25, 400);
    assert_eq!(repeat, KeyRepeatState::Idle);

    // press starts waiting for initial delay
    repeat.on_key_press(30, t0, 25, 400);
    assert_eq!(repeat.next_timeout(t0), Some(Duration::from_millis(400)));
    assert_eq!(repeat.tick(t0 + Duration::from_millis(399), 25), vec![]);

    // crossing delay emits first repeat and enters repeating interval (40ms for 25/s)
    assert_eq!(repeat.tick(t0 + Duration::from_millis(400), 25), vec![30]);
    assert_eq!(
        repeat.next_timeout(t0 + Duration::from_millis(400)),
        Some(Duration::from_millis(40))
    );
    assert_eq!(
        repeat.tick(t0 + Duration::from_millis(480), 25),
        vec![30, 30]
    );

    // releasing another key does not stop current repeat
    repeat.on_key_release(31);
    assert!(matches!(
        repeat,
        KeyRepeatState::Repeating { scancode: 30, .. }
    ));

    // releasing active key stops repeat
    repeat.on_key_release(30);
    assert_eq!(repeat, KeyRepeatState::Idle);
    assert_eq!(repeat.next_timeout(t0 + Duration::from_millis(500)), None);

    // stop() clears active repeat (leave / focus loss)
    repeat.on_key_press(14, t0, 25, 400);
    repeat.stop();
    assert_eq!(repeat, KeyRepeatState::Idle);
}

#[test]
fn input_state_tick_repeat_emits_translated_key_events() {
    let mut input = InputState::new();
    let t0 = Instant::now();
    input.xkb.update_fallback_modifier(42, true);
    input.repeat.on_key_press(30, t0, 25, 400);

    let events = input.tick_repeat(t0 + Duration::from_millis(400));
    assert_eq!(
        events,
        vec![WindowEvent::Key {
            scancode: 30,
            keysym: 'A' as u32,
            pressed: true,
            repeat: true,
            text: Some("A".to_string()),
            modifiers: KeyModifiers {
                shift: true,
                ..KeyModifiers::default()
            },
        }]
    );
}

#[test]
fn pointer_scroll_normalization_sign_and_precedence() {
    // v120: negative Wayland axis = scroll up => positive delta
    let mut f = PendingPointerFrame::default();
    f.add_v120(-120);
    f.add_continuous(-15.0);
    assert_eq!(f.resolve_scroll_delta(), Some(1.0));

    let mut f = PendingPointerFrame::default();
    f.add_v120(60);
    assert_eq!(f.resolve_scroll_delta(), Some(-0.5));

    // discrete takes precedence over continuous
    let mut f = PendingPointerFrame::default();
    f.add_discrete(-2);
    f.add_continuous(-30.0);
    assert_eq!(f.resolve_scroll_delta(), Some(2.0));

    // continuous fallback divides by 15.0 and negates
    let mut f = PendingPointerFrame::default();
    f.add_continuous(15.0);
    assert_eq!(f.resolve_scroll_delta(), Some(-1.0));

    // flush_into emits motion, buttons, wheel and resets
    let mut f = PendingPointerFrame {
        motion: Some((10.0, 20.0)),
        ..PendingPointerFrame::default()
    };
    f.buttons.push((MouseButton::Left, true));
    f.add_v120(-120);
    let mut events = Vec::new();
    f.flush_into(&mut events);
    assert_eq!(
        events,
        vec![
            WindowEvent::PointerMoved { x: 10.0, y: 20.0 },
            WindowEvent::PointerButton {
                button: MouseButton::Left,
                pressed: true,
            },
            WindowEvent::PointerWheel { delta: 1.0 },
        ]
    );
    assert_eq!(f.resolve_scroll_delta(), None);
}

#[test]
fn linux_button_code_mapping() {
    assert_eq!(map_linux_button(BTN_LEFT), Some(MouseButton::Left));
    assert_eq!(map_linux_button(BTN_RIGHT), Some(MouseButton::Right));
    assert_eq!(map_linux_button(BTN_MIDDLE), Some(MouseButton::Middle));
    assert_eq!(map_linux_button(BTN_SIDE), Some(MouseButton::Back));
    assert_eq!(map_linux_button(BTN_EXTRA), Some(MouseButton::Forward));
    assert_eq!(map_linux_button(0x115), None);
}
