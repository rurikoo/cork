use std::io::Write;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use wayland_client::protocol::wl_keyboard::KeymapFormat;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy};
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_pointer_constraints_v1::ZwpPointerConstraintsV1;
use wayland_protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1;

use super::input::InputState;
use super::pointer::{
    BTN_EXTRA, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, BTN_SIDE, PendingPointerFrame, map_linux_button,
};
use super::repeat::KeyRepeatState;
use super::state::WaylandState;
use super::xkb::{XkbState, is_libxkbcommon_loaded};
use super::xkb_fallback::{filter_control_chars, is_modifier_scancode};
use super::{KeyModifiers, MouseButton, WindowEvent};

#[test]
fn xkb_fallback_translates_normal_shifted_and_control_keys() {
    let mut xkb = XkbState::new();

    assert_eq!(
        xkb.translate_key_press(30),
        ('a' as u32, Some("a".to_string()))
    );
    assert_eq!(
        xkb.translate_key_press(2),
        ('1' as u32, Some("1".to_string()))
    );
    assert_eq!(
        xkb.translate_key_press(57),
        (' ' as u32, Some(" ".to_string()))
    );

    // enter, backspace, tab, escape produce keysyms with no text
    assert_eq!(xkb.translate_key_press(28), (0xff0d, None));
    assert_eq!(xkb.translate_key_press(14), (0xff08, None));
    assert_eq!(xkb.translate_key_press(15), (0xff09, None));
    assert_eq!(xkb.translate_key_press(1), (0xff1b, None));

    // shift transforms printable output
    xkb.update_fallback_modifier(42, true);
    assert!(xkb.modifiers().shift);
    assert_eq!(
        xkb.translate_key_press(30),
        ('A' as u32, Some("A".to_string()))
    );
    assert_eq!(
        xkb.translate_key_press(2),
        ('!' as u32, Some("!".to_string()))
    );
    assert_eq!(
        xkb.translate_key_press(53),
        ('?' as u32, Some("?".to_string()))
    );

    // holding both shifts keeps shift active until both release
    xkb.update_fallback_modifier(54, true);
    xkb.update_fallback_modifier(42, false);
    assert!(xkb.modifiers().shift);
    xkb.update_fallback_modifier(54, false);
    assert!(!xkb.modifiers().shift);

    // ctrl suppresses text output (e.g. Ctrl+C)
    xkb.update_fallback_modifier(29, true);
    assert!(xkb.modifiers().ctrl);
    assert_eq!(xkb.translate_key_press(46), ('c' as u32, None));
    assert_eq!(xkb.translate_key_release(46), 'c' as u32);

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
    assert_eq!(xkb.translate_key_press(30), (0x00e9, Some("é".to_string())));
    assert_eq!(xkb.translate_key_press(28), (0xff0d, None));

    // Shift bit is 1 << 0 in standard XKB core modifier mask
    xkb.update_modifiers(1, 0, 0, 0);
    assert!(xkb.modifiers().shift);
    assert_eq!(xkb.translate_key_press(30), (0x00c9, Some("É".to_string())));
}

#[test]
fn xkb_compose_dead_key_and_reset_when_available() {
    if !is_libxkbcommon_loaded() {
        return;
    }
    let keymap = concat!(
        "xkb_keymap {\n",
        "  xkb_keycodes { <AE12> = 21; <AD03> = 26; };\n",
        "  xkb_types {\n",
        "    type \"ONE_LEVEL\" { modifiers = None; level_name[Level1] = \"Any\"; };\n",
        "  };\n",
        "  xkb_compatibility { interpret Any + AnyOf(all) { action = NoAction(); }; };\n",
        "  xkb_symbols {\n",
        "    key <AE12> { repeat = No, [ dead_acute ] };\n",
        "    key <AD03> { [ e ] };\n",
        "  };\n",
        "};\n\0",
    );

    let raw_fd =
        unsafe { libc::memfd_create(c"cork-xkb-compose-test".as_ptr(), libc::MFD_CLOEXEC) };
    assert!(raw_fd >= 0);
    let mut file = unsafe { std::fs::File::from_raw_fd(raw_fd) };
    file.write_all(keymap.as_bytes()).unwrap();
    let fd: OwnedFd = file.into();

    let mut xkb = XkbState::new();
    xkb.load_keymap_fd(fd, keymap.len() as u32, KeymapFormat::XkbV1);
    assert!(!xkb.key_repeats(13));
    assert!(xkb.key_repeats(18));
    if !xkb.load_compose_table_for_test("<dead_acute> <e> : \"é\" eacute\n") {
        return;
    }

    // dead_acute starts compose (no text), release does not advance compose, then 'e' yields "é"
    assert_eq!(xkb.translate_key_press(13), (0xfe51, None));
    assert_eq!(xkb.translate_key_release(13), 0xfe51);
    assert_eq!(
        xkb.translate_key_press(18),
        ('e' as u32, Some("é".to_string()))
    );

    // reset_compose cancels in-progress dead key so the following 'e' produces plain "e"
    assert_eq!(xkb.translate_key_press(13), (0xfe51, None));
    xkb.reset_compose();
    assert_eq!(
        xkb.translate_key_press(18),
        ('e' as u32, Some("e".to_string()))
    );
}

#[test]
fn fallback_modifiers_sync_from_keyboard_enter_keys() {
    let mut xkb = XkbState::new();
    let mut enter_bytes = Vec::new();
    for sc in [42u32, 29u32, 30u32] {
        enter_bytes.extend_from_slice(&sc.to_ne_bytes());
    }
    xkb.sync_fallback_modifiers_from_enter(&enter_bytes);
    assert_eq!(
        xkb.modifiers(),
        KeyModifiers {
            shift: true,
            ctrl: true,
            alt: false,
            logo: false,
        }
    );

    // subsequent Enter replaces prior fallback modifiers
    let alt_bytes = 56u32.to_ne_bytes();
    xkb.sync_fallback_modifiers_from_enter(&alt_bytes);
    assert_eq!(
        xkb.modifiers(),
        KeyModifiers {
            shift: false,
            ctrl: false,
            alt: true,
            logo: false,
        }
    );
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
fn key_repeat_adopts_live_positive_rate_change() {
    let t0 = Instant::now();
    let mut repeat = KeyRepeatState::Idle;
    repeat.on_key_press(30, t0, 25, 400);

    // first fire at 400ms schedules next fire at +40ms (25/s -> 440ms)
    assert_eq!(repeat.tick(t0 + Duration::from_millis(400), 25), vec![30]);
    assert_eq!(
        repeat.next_timeout(t0 + Duration::from_millis(400)),
        Some(Duration::from_millis(40))
    );

    // live rate update to 50/s (20ms interval) applies immediately on next step without releasing
    assert_eq!(
        repeat.tick(t0 + Duration::from_millis(480), 50),
        vec![30, 30, 30]
    );
    assert_eq!(
        repeat.next_timeout(t0 + Duration::from_millis(480)),
        Some(Duration::from_millis(20))
    );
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

    // flush_into emits actions in arrival order, coalesces adjacent motion, and resets
    let mut f = PendingPointerFrame::default();
    f.push_motion(1.0, 2.0);
    f.push_motion(10.0, 20.0);
    f.push_button(MouseButton::Left, true);
    f.push_motion(30.0, 40.0);
    f.push_motion(50.0, 60.0);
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
            WindowEvent::PointerMoved { x: 50.0, y: 60.0 },
            WindowEvent::PointerWheel { delta: 1.0 },
        ]
    );
    assert_eq!(f.resolve_scroll_delta(), None);

    // button before later motion in the same frame preserves order
    let mut f = PendingPointerFrame::default();
    f.push_button(MouseButton::Right, true);
    f.push_motion(12.0, 34.0);
    let mut events = Vec::new();
    f.flush_into(&mut events);
    assert_eq!(
        events,
        vec![
            WindowEvent::PointerButton {
                button: MouseButton::Right,
                pressed: true,
            },
            WindowEvent::PointerMoved { x: 12.0, y: 34.0 },
        ]
    );

    // clear discards buffered actions and scroll
    f.push_motion(1.0, 1.0);
    f.push_button(MouseButton::Left, true);
    f.add_v120(-120);
    f.clear();
    let mut events = Vec::new();
    f.flush_into(&mut events);
    assert_eq!(events, Vec::new());
}

#[test]
fn set_pointer_locked_requires_constraints_and_relative_pointer_manager() {
    let (client_sock, _server_sock) = UnixStream::pair().expect("socketpair");
    let conn = Connection::from_socket(client_sock).expect("wayland connection from socket");
    let eq = conn.new_event_queue::<WaylandState>();
    let qh = eq.handle();
    let backend = conn.backend().downgrade();
    let surface = WlSurface::inert(backend.clone());

    // missing both managers
    let mut input = InputState::new();
    input.pointer = Some(WlPointer::inert(backend.clone()));
    assert!(!input.set_pointer_locked(true, Some(&surface), &qh));
    assert!(!input.pointer_locked);

    // missing relative_pointer_manager
    input.pointer_constraints = Some(ZwpPointerConstraintsV1::inert(backend.clone()));
    assert!(!input.set_pointer_locked(true, Some(&surface), &qh));
    assert!(!input.pointer_locked);

    // missing pointer_constraints
    input.pointer_constraints = None;
    input.relative_pointer_manager = Some(ZwpRelativePointerManagerV1::inert(backend));
    assert!(!input.set_pointer_locked(true, Some(&surface), &qh));
    assert!(!input.pointer_lock_requested);
    assert!(!input.pointer_locked);
}

#[test]
fn release_pointer_clears_pending_and_emits_reset() {
    let mut input = InputState::new();
    input.pointer_enter_serial = Some(7);
    input.pointer_lock_requested = true;
    input.pointer_locked = true;
    input.pending_pointer.push_motion(5.0, 6.0);
    let mut events = Vec::new();
    input.release_pointer(Some(&mut events));
    assert_eq!(
        events,
        vec![
            WindowEvent::PointerLockChanged(false),
            WindowEvent::PointerReset
        ]
    );
    assert_eq!(input.pointer_enter_serial, None);
    assert!(!input.pointer_lock_requested);
    assert!(!input.pointer_locked);

    let mut flushed = Vec::new();
    input.pending_pointer.flush_into(&mut flushed);
    assert_eq!(flushed, Vec::new());
}

#[test]
fn text_input_done_serial_resolves_originating_session_and_resets_compose_on_switch() {
    let (client_sock, _server_sock) = UnixStream::pair().expect("socketpair");
    let conn = Connection::from_socket(client_sock).expect("wayland connection from socket");
    let eq = conn.new_event_queue::<WaylandState>();
    let qh = eq.handle();

    let mut input = InputState::new();
    // record commit 1 -> session 1, commit 2 -> session 2, commit 3 -> None
    input.record_text_input_commit(Some(1));
    input.record_text_input_commit(Some(2));
    input.record_text_input_commit(None);

    // stale Done for commit 1 resolves to session 1 (and stays valid for repeated Done on 1)
    assert_eq!(input.resolve_text_input_done_serial(1), Some(1));
    assert_eq!(input.resolve_text_input_done_serial(1), Some(1));
    // Done for commit 2 prunes 1 and resolves to session 2
    assert_eq!(input.resolve_text_input_done_serial(2), Some(2));
    assert_eq!(input.resolve_text_input_done_serial(1), None);
    // Done for commit 3 (disable) resolves to None
    assert_eq!(input.resolve_text_input_done_serial(3), None);

    // changing textbox session stops active key repeat and resets compose state
    let t0 = Instant::now();
    input.repeat.on_key_press(30, t0, 25, 400);
    input.set_text_input_active(Some(1), &qh);
    assert_eq!(input.repeat, KeyRepeatState::Idle);

    if is_libxkbcommon_loaded() {
        let keymap = concat!(
            "xkb_keymap {\n",
            "  xkb_keycodes { <AE12> = 21; <AD03> = 26; };\n",
            "  xkb_types { type \"ONE_LEVEL\" { modifiers = None; level_name[Level1] = \"Any\"; }; };\n",
            "  xkb_compatibility { interpret Any + AnyOf(all) { action = NoAction(); }; };\n",
            "  xkb_symbols { key <AE12> { [ dead_acute ] }; key <AD03> { [ e ] }; };\n",
            "};\n\0",
        );
        let raw_fd = unsafe { libc::memfd_create(c"cork-xkb-switch".as_ptr(), libc::MFD_CLOEXEC) };
        let mut file = unsafe { std::fs::File::from_raw_fd(raw_fd) };
        file.write_all(keymap.as_bytes()).unwrap();
        input
            .xkb
            .load_keymap_fd(file.into(), keymap.len() as u32, KeymapFormat::XkbV1);
        if input
            .xkb
            .load_compose_table_for_test("<dead_acute> <e> : \"é\" eacute\n")
        {
            assert_eq!(input.xkb.translate_key_press(13), (0xfe51, None));
            input.set_text_input_active(Some(2), &qh);
            assert_eq!(
                input.xkb.translate_key_press(18),
                ('e' as u32, Some("e".to_string()))
            );
        }
    }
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
