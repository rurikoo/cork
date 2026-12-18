use jni::roblox::TextBoxCommand;
use linker::window::{KeyModifiers, MouseButton, WindowEvent};

use super::input_state::{InputAction, InputStateMachine, map_mouse_button};
use super::keymap::{
    SCANCODE_BACKSPACE, SCANCODE_DELETE, SCANCODE_END, SCANCODE_ENTER, SCANCODE_ESC, SCANCODE_HOME,
    SCANCODE_KPENTER, SCANCODE_LEFT, SCANCODE_RIGHT, evdev_to_android_keycode,
};
use super::textbox::cursor_utf16;

fn key(scancode: u32, pressed: bool, text: Option<&str>) -> WindowEvent {
    key_with_repeat(scancode, pressed, false, text)
}

fn key_with_repeat(scancode: u32, pressed: bool, repeat: bool, text: Option<&str>) -> WindowEvent {
    WindowEvent::Key {
        scancode,
        keysym: 0,
        pressed,
        repeat,
        text: text.map(str::to_owned),
        modifiers: KeyModifiers::default(),
    }
}

fn run(sm: &mut InputStateMachine, event: &WindowEvent) -> Vec<InputAction> {
    let mut out = Vec::new();
    sm.handle_window_event(event, &mut out);
    out
}

fn show_box(ptr: i64, text: &str, multiline: bool, manual_focus_release: bool) -> TextBoxCommand {
    TextBoxCommand::Show {
        textbox_ptr: ptr,
        use_overlay: false,
        initial_text: text.to_owned(),
        selection_utf16: None,
        multiline,
        manual_focus_release,
        editable: true,
    }
}

fn sync(text: &str, cursor_utf16: i32) -> InputAction {
    InputAction::SyncText {
        text: text.to_owned(),
        cursor_utf16,
    }
}

fn pass(ptr: i64, text: &str, enter_pressed: bool, cursor_utf16: i32) -> InputAction {
    InputAction::PassText {
        textbox_ptr: ptr,
        text: text.to_owned(),
        enter_pressed,
        cursor_utf16,
    }
}

fn mv(x: f32, y: f32, dx: f32, dy: f32) -> InputAction {
    InputAction::MouseMove { x, y, dx, dy }
}

fn btn(x: f32, y: f32, pressed: bool, button: i32) -> InputAction {
    InputAction::MouseButton {
        x,
        y,
        pressed,
        button,
    }
}

fn key_act(pressed: bool, scancode: i32, keycode: i32) -> InputAction {
    InputAction::KeyEvent {
        pressed,
        scancode,
        keycode,
        repeat: false,
    }
}

#[test]
fn keymap_covers_letters_digits_modifiers_arrows_fkeys_numpad_and_unknown() {
    let cases = [
        (30, 29),
        (17, 51),
        (31, 47),
        (32, 32),
        (44, 54),
        (11, 7),
        (2, 8),
        (10, 16),
        (12, 69),
        (41, 68),
        (53, 76),
        (1, 111),
        (14, 67),
        (28, 66),
        (57, 62),
        (111, 112),
        (42, 59),
        (54, 60),
        (29, 113),
        (97, 114),
        (56, 57),
        (100, 58),
        (125, 117),
        (58, 115),
        (103, 19),
        (108, 20),
        (105, 21),
        (106, 22),
        (102, 122),
        (107, 123),
        (104, 92),
        (109, 93),
        (59, 131),
        (68, 140),
        (87, 141),
        (88, 142),
        (82, 144),
        (79, 145),
        (73, 153),
        (98, 154),
        (96, 160),
        (117, 161),
    ];
    for (scancode, android) in cases {
        assert_eq!(evdev_to_android_keycode(scancode), Some(android));
    }
    assert_eq!(evdev_to_android_keycode(0), None);
    assert_eq!(evdev_to_android_keycode(999), None);
}

#[test]
fn pointer_moves_deltas_lock_buttons_and_wheel_clamping() {
    let mut sm = InputStateMachine::default();

    assert_eq!(
        run(&mut sm, &WindowEvent::PointerMoved { x: 100.0, y: 50.0 }),
        vec![mv(100.0, 50.0, 0.0, 0.0)]
    );
    assert_eq!(
        run(&mut sm, &WindowEvent::PointerMoved { x: 115.0, y: 40.0 }),
        vec![mv(115.0, 40.0, 15.0, -10.0)]
    );
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::PointerRelativeMoved { dx: 5.0, dy: -3.0 }
        ),
        []
    );

    sm.set_pointer_locked(true);
    assert_eq!(
        run(&mut sm, &WindowEvent::PointerMoved { x: 500.0, y: 500.0 }),
        []
    );
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::PointerRelativeMoved { dx: 7.5, dy: -2.5 }
        ),
        vec![mv(115.0, 40.0, 7.5, -2.5)]
    );

    assert_eq!(map_mouse_button(MouseButton::Left), 0);
    assert_eq!(map_mouse_button(MouseButton::Right), 1);
    assert_eq!(map_mouse_button(MouseButton::Middle), 3);
    assert_eq!(map_mouse_button(MouseButton::Back), 7);
    assert_eq!(map_mouse_button(MouseButton::Forward), 15);

    let left_down = WindowEvent::PointerButton {
        button: MouseButton::Left,
        pressed: true,
    };
    assert_eq!(run(&mut sm, &left_down), vec![btn(115.0, 40.0, true, 0)]);
    assert_eq!(run(&mut sm, &left_down), []);

    sm.set_pointer_locked(false);
    let _ = run(&mut sm, &WindowEvent::PointerMoved { x: -12.0, y: -4.0 });
    assert_eq!(
        run(&mut sm, &WindowEvent::PointerWheel { delta: 1.0 }),
        vec![InputAction::MouseWheel {
            x: 0.0,
            y: 0.0,
            delta: 1.0,
        }]
    );
}

#[test]
fn focus_loss_releases_held_buttons_and_keys() {
    let mut sm = InputStateMachine::default();
    let _ = run(&mut sm, &WindowEvent::PointerMoved { x: 20.0, y: 30.0 });
    let _ = run(
        &mut sm,
        &WindowEvent::PointerButton {
            button: MouseButton::Right,
            pressed: true,
        },
    );
    let _ = run(&mut sm, &key(17, true, Some("w")));

    assert_eq!(
        run(&mut sm, &WindowEvent::FocusChanged(false)),
        vec![btn(20.0, 30.0, false, 1), key_act(false, 17, 51)]
    );
    assert_eq!(run(&mut sm, &WindowEvent::FocusChanged(false)), []);
}

#[test]
fn textbox_show_preserves_initial_text_utf16_cursor_and_editing() {
    let mut sm = InputStateMachine::default();
    sm.apply_textbox_command(TextBoxCommand::Show {
        textbox_ptr: 42,
        use_overlay: true,
        initial_text: "hi".to_owned(),
        selection_utf16: None,
        multiline: false,
        manual_focus_release: false,
        editable: true,
    });
    assert!(sm.text_input_session().is_some());

    assert_eq!(
        run(&mut sm, &key(30, true, Some("😀"))),
        vec![sync("hi😀", 4), pass(42, "hi😀", false, 4)]
    );
    assert_eq!(cursor_utf16("hi😀", "hi😀".len()), 4);
    assert_eq!(
        run(&mut sm, &key(SCANCODE_LEFT, true, None)),
        vec![sync("hi😀", 2)]
    );
    assert_eq!(
        run(&mut sm, &key(SCANCODE_HOME, true, None)),
        vec![sync("hi😀", 0)]
    );
    assert_eq!(
        run(&mut sm, &key(SCANCODE_RIGHT, true, None)),
        vec![sync("hi😀", 1)]
    );
    assert_eq!(
        run(&mut sm, &key(SCANCODE_DELETE, true, None)),
        vec![sync("h😀", 1), pass(42, "h😀", false, 1)]
    );
    let _ = run(&mut sm, &key(SCANCODE_END, true, None));
    assert_eq!(
        run(&mut sm, &key(SCANCODE_BACKSPACE, true, None)),
        vec![sync("h", 1), pass(42, "h", false, 1)]
    );
    let session = sm.text_input_session().expect("active textbox session");
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::TextCommit {
                session,
                text: "ello".to_owned(),
            }
        ),
        vec![sync("hello", 5), pass(42, "hello", false, 5)]
    );
}

#[test]
fn textbox_enter_escape_lua_sync_and_gameplay_key_isolation() {
    let mut sm = InputStateMachine::default();

    assert_eq!(
        run(&mut sm, &key(17, true, Some("w"))),
        vec![key_act(true, 17, 51)]
    );
    sm.apply_textbox_command(show_box(10, "chat", false, false));

    // releasing W pressed before TextBox opened still releases the held gameplay key
    assert_eq!(
        run(&mut sm, &key(17, false, None)),
        vec![key_act(false, 17, 51)]
    );
    // typing while active never emits gameplay KeyEvent
    let typed = run(&mut sm, &key(30, true, Some("a")));
    assert!(
        typed
            .iter()
            .all(|a| !matches!(a, InputAction::KeyEvent { .. }))
    );
    assert_eq!(run(&mut sm, &key(30, false, None)), []);

    // single-line Enter sends SyncText + ReturnPressed + PassText(enter=true) and deactivates
    assert_eq!(
        run(&mut sm, &key(SCANCODE_ENTER, true, None)),
        vec![
            sync("chata", 5),
            InputAction::ReturnPressed { textbox_ptr: 10 },
            pass(10, "chata", true, 5),
        ]
    );
    assert!(sm.text_input_session().is_none());

    // manual_focus_release keeps TextBox active on Enter without PassText(enter=true)
    sm.apply_textbox_command(show_box(11, "stay", false, true));
    assert_eq!(
        run(&mut sm, &key(SCANCODE_KPENTER, true, None)),
        vec![
            sync("stay", 4),
            InputAction::ReturnPressed { textbox_ptr: 11 }
        ]
    );
    assert!(sm.text_input_session().is_some());
    assert_eq!(
        run(&mut sm, &key(SCANCODE_ESC, true, None)),
        vec![InputAction::ReleaseFocus { textbox_ptr: 11 }]
    );
    assert!(sm.text_input_session().is_none());

    // multiline Enter inserts '\n'
    sm.apply_textbox_command(show_box(12, "line1", true, false));
    assert_eq!(
        run(&mut sm, &key(SCANCODE_ENTER, true, None)),
        vec![sync("line1\n", 6), pass(12, "line1\n", false, 6)]
    );

    // LuaTextChanged updates buffer and clamps cursor to a valid UTF-8 boundary
    let _ = run(&mut sm, &key(SCANCODE_HOME, true, None));
    let _ = run(&mut sm, &key(SCANCODE_RIGHT, true, None));
    sm.apply_textbox_command(TextBoxCommand::LuaTextChanged {
        text: "😀".to_owned(),
        selection_utf16: None,
    });
    assert_eq!(
        run(&mut sm, &key(SCANCODE_RIGHT, true, None)),
        vec![sync("😀", 2)]
    );

    sm.apply_textbox_command(TextBoxCommand::Hide);
    assert!(sm.text_input_session().is_none());
}

#[test]
fn pointer_reset_releases_only_held_buttons() {
    let mut sm = InputStateMachine::default();
    let _ = run(&mut sm, &WindowEvent::PointerMoved { x: 10.0, y: 20.0 });
    let _ = run(
        &mut sm,
        &WindowEvent::PointerButton {
            button: MouseButton::Left,
            pressed: true,
        },
    );
    let _ = run(&mut sm, &key(17, true, Some("w")));

    assert_eq!(
        run(&mut sm, &WindowEvent::PointerReset),
        vec![btn(10.0, 20.0, false, 0)]
    );
    assert_eq!(run(&mut sm, &WindowEvent::PointerReset), []);
    // next PointerMoved after PointerReset establishes a fresh baseline with zero delta
    assert_eq!(
        run(&mut sm, &WindowEvent::PointerMoved { x: 70.0, y: 50.0 }),
        vec![mv(70.0, 50.0, 0.0, 0.0)]
    );
    // held key was not released by PointerReset
    assert_eq!(
        run(&mut sm, &key(17, false, None)),
        vec![key_act(false, 17, 51)]
    );
}

#[test]
fn keyboard_reset_releases_only_held_keys() {
    let mut sm = InputStateMachine::default();
    let _ = run(&mut sm, &WindowEvent::PointerMoved { x: 15.0, y: 25.0 });
    let _ = run(
        &mut sm,
        &WindowEvent::PointerButton {
            button: MouseButton::Right,
            pressed: true,
        },
    );
    let _ = run(&mut sm, &key(17, true, Some("w")));

    assert_eq!(
        run(&mut sm, &WindowEvent::KeyboardReset),
        vec![key_act(false, 17, 51)]
    );
    assert_eq!(run(&mut sm, &WindowEvent::KeyboardReset), []);
    // held mouse button was not released by KeyboardReset
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::PointerButton {
                button: MouseButton::Right,
                pressed: false,
            }
        ),
        vec![btn(15.0, 25.0, false, 1)]
    );
}

#[test]
fn negotiated_pointer_lock_false_keeps_and_restores_absolute_motion() {
    let mut sm = InputStateMachine::default();

    // negotiated false keeps absolute PointerMoved active
    sm.set_pointer_locked(false);
    assert_eq!(
        run(&mut sm, &WindowEvent::PointerMoved { x: 40.0, y: 60.0 }),
        vec![mv(40.0, 60.0, 0.0, 0.0)]
    );
    assert_eq!(
        run(&mut sm, &WindowEvent::PointerMoved { x: 55.0, y: 65.0 }),
        vec![mv(55.0, 65.0, 15.0, 5.0)]
    );

    // lock acquired -> absolute suppressed, relative forwarded
    sm.set_pointer_locked(true);
    assert_eq!(
        run(&mut sm, &WindowEvent::PointerMoved { x: 200.0, y: 200.0 }),
        []
    );
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::PointerRelativeMoved { dx: 3.0, dy: -4.0 }
        ),
        vec![mv(55.0, 65.0, 3.0, -4.0)]
    );

    // lock lost / negotiated false -> absolute motion restored
    sm.set_pointer_locked(false);
    assert_eq!(
        run(&mut sm, &WindowEvent::PointerMoved { x: 60.0, y: 70.0 }),
        vec![mv(60.0, 70.0, 5.0, 5.0)]
    );
}

#[test]
fn textbox_session_generation_advances_across_replacements_and_clears() {
    let mut sm = InputStateMachine::default();
    assert_eq!(sm.text_input_session(), None);

    sm.apply_textbox_command(show_box(1, "a", false, false));
    let g1 = sm.text_input_session().expect("session after Show(A)");

    // LuaTextChanged updates buffer without advancing session generation
    sm.apply_textbox_command(TextBoxCommand::LuaTextChanged {
        text: "a2".to_owned(),
        selection_utf16: None,
    });
    assert_eq!(sm.text_input_session(), Some(g1));

    // direct replacement Show(B) without intermediate Hide advances generation
    sm.apply_textbox_command(show_box(2, "b", false, false));
    let g2 = sm.text_input_session().expect("session after Show(B)");
    assert_ne!(g2, g1);

    // Hide + Show(C) in one drain still advances generation
    sm.apply_textbox_command(TextBoxCommand::Hide);
    sm.apply_textbox_command(show_box(3, "c", false, false));
    let g3 = sm
        .text_input_session()
        .expect("session after Hide + Show(C)");
    assert_ne!(g3, g2);

    // Escape deactivates session
    let _ = run(&mut sm, &key(SCANCODE_ESC, true, None));
    assert_eq!(sm.text_input_session(), None);

    // Hide deactivates session
    sm.apply_textbox_command(show_box(4, "d", false, false));
    let g4 = sm.text_input_session().expect("session after Show(D)");
    assert_ne!(g4, g3);
    sm.apply_textbox_command(TextBoxCommand::Hide);
    assert_eq!(sm.text_input_session(), None);
}

#[test]
fn pointer_lock_changed_event_controls_motion_routing_in_order() {
    let mut sm = InputStateMachine::default();
    assert_eq!(
        run(&mut sm, &WindowEvent::PointerMoved { x: 10.0, y: 20.0 }),
        vec![mv(10.0, 20.0, 0.0, 0.0)]
    );
    assert_eq!(run(&mut sm, &WindowEvent::PointerLockChanged(true)), []);
    assert_eq!(
        run(&mut sm, &WindowEvent::PointerMoved { x: 99.0, y: 99.0 }),
        []
    );
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::PointerRelativeMoved { dx: 4.0, dy: -2.0 }
        ),
        vec![mv(10.0, 20.0, 4.0, -2.0)]
    );
    assert_eq!(run(&mut sm, &WindowEvent::PointerLockChanged(false)), []);
    assert_eq!(
        run(&mut sm, &WindowEvent::PointerMoved { x: 25.0, y: 30.0 }),
        vec![mv(25.0, 30.0, 15.0, 10.0)]
    );
}

#[test]
fn stale_text_commit_rejected_and_single_line_strips_line_breaks() {
    let mut sm = InputStateMachine::default();
    sm.apply_textbox_command(show_box(1, "", false, false));
    let s1 = sm.text_input_session().unwrap();

    // single-line IME commit strips \r and \n; pure newline emits nothing
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::TextCommit {
                session: s1,
                text: "first\r\nsecond".to_owned(),
            }
        ),
        vec![sync("firstsecond", 11), pass(1, "firstsecond", false, 11)]
    );
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::TextCommit {
                session: s1,
                text: "\n\r".to_owned(),
            }
        ),
        []
    );

    // switch to textbox B -> queued commit from A (s1) is ignored
    sm.apply_textbox_command(show_box(2, "", true, false));
    let s2 = sm.text_input_session().unwrap();
    assert_ne!(s1, s2);
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::TextCommit {
                session: s1,
                text: "stale".to_owned(),
            }
        ),
        []
    );

    // multiline textbox B accepts its own commit with line breaks intact
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::TextCommit {
                session: s2,
                text: "a\nb".to_owned(),
            }
        ),
        vec![sync("a\nb", 3), pass(2, "a\nb", false, 3)]
    );
}

#[test]
fn held_key_repeats_do_not_cross_input_targets() {
    let mut sm = InputStateMachine::default();

    // press A in gameplay -> opens textbox -> repeat A must not insert into textbox
    assert_eq!(
        run(&mut sm, &key(30, true, Some("a"))),
        vec![key_act(true, 30, 29)]
    );
    sm.apply_textbox_command(show_box(1, "", false, false));
    assert_eq!(
        run(&mut sm, &key_with_repeat(30, true, true, Some("a"))),
        []
    );
    // releasing A still releases gameplay key
    assert_eq!(
        run(&mut sm, &key(30, false, None)),
        vec![key_act(false, 30, 29)]
    );

    // press B in textbox -> repeat B works in same textbox -> press/release Shift does not break repeat
    assert_eq!(
        run(&mut sm, &key(48, true, Some("b"))),
        vec![sync("b", 1), pass(1, "b", false, 1)]
    );
    assert_eq!(run(&mut sm, &key(42, true, None)), []);
    assert_eq!(run(&mut sm, &key(42, false, None)), []);
    assert_eq!(
        run(&mut sm, &key_with_repeat(48, true, true, Some("b"))),
        vec![sync("bb", 2), pass(1, "bb", false, 2)]
    );
    sm.apply_textbox_command(TextBoxCommand::Hide);
    assert_eq!(
        run(&mut sm, &key_with_repeat(48, true, true, Some("b"))),
        []
    );
    assert_eq!(run(&mut sm, &key(48, false, None)), []);
}

#[test]
fn game_text_input_selection_sets_cursor_and_replaces_range() {
    let mut sm = InputStateMachine::default();
    sm.apply_textbox_command(TextBoxCommand::Show {
        textbox_ptr: 0,
        use_overlay: false,
        initial_text: "abcd".to_owned(),
        selection_utf16: Some((1, 1)),
        multiline: false,
        manual_focus_release: false,
        editable: true,
    });
    let s1 = sm.text_input_session().unwrap();
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::TextCommit {
                session: s1,
                text: "X".to_owned(),
            }
        ),
        vec![sync("aXbcd", 2), pass(0, "aXbcd", false, 2)]
    );

    // LuaTextChanged with a range selection replaces that span on next commit
    sm.apply_textbox_command(TextBoxCommand::LuaTextChanged {
        text: "abcd".to_owned(),
        selection_utf16: Some((1, 3)),
    });
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::TextCommit {
                session: s1,
                text: "X".to_owned(),
            }
        ),
        vec![sync("aXd", 2), pass(0, "aXd", false, 2)]
    );

    // Left/Right on a nonempty selection collapse to the corresponding endpoint before stepping
    sm.apply_textbox_command(TextBoxCommand::LuaTextChanged {
        text: "abcd".to_owned(),
        selection_utf16: Some((1, 3)),
    });
    assert_eq!(
        run(&mut sm, &key(SCANCODE_LEFT, true, None)),
        vec![sync("abcd", 1)]
    );
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::TextCommit {
                session: s1,
                text: "X".to_owned(),
            }
        ),
        vec![sync("aXbcd", 2), pass(0, "aXbcd", false, 2)]
    );

    sm.apply_textbox_command(TextBoxCommand::LuaTextChanged {
        text: "abcd".to_owned(),
        selection_utf16: Some((1, 3)),
    });
    assert_eq!(
        run(&mut sm, &key(SCANCODE_RIGHT, true, None)),
        vec![sync("abcd", 3)]
    );
    assert_eq!(
        run(
            &mut sm,
            &WindowEvent::TextCommit {
                session: s1,
                text: "X".to_owned(),
            }
        ),
        vec![sync("abcXd", 4), pass(0, "abcXd", false, 4)]
    );
}
