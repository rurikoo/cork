use jni::roblox::TextBoxCommand;
use linker::window::{KeyModifiers, MouseButton, WindowEvent};

use super::input_state::{InputAction, InputStateMachine, map_mouse_button};
use super::keymap::{
    SCANCODE_BACKSPACE, SCANCODE_DELETE, SCANCODE_END, SCANCODE_ENTER, SCANCODE_ESC, SCANCODE_HOME,
    SCANCODE_KPENTER, SCANCODE_LEFT, SCANCODE_RIGHT, evdev_to_android_keycode,
};
use super::textbox::cursor_utf16;

fn key(scancode: u32, pressed: bool, text: Option<&str>) -> WindowEvent {
    WindowEvent::Key {
        scancode,
        keysym: 0,
        pressed,
        repeat: false,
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
        multiline: false,
        manual_focus_release: false,
        editable: true,
    });
    assert!(sm.is_text_input_active());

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
    assert_eq!(
        run(&mut sm, &WindowEvent::TextCommit("ello".to_owned())),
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
    assert!(!sm.is_text_input_active());

    // manual_focus_release keeps TextBox active on Enter without PassText(enter=true)
    sm.apply_textbox_command(show_box(11, "stay", false, true));
    assert_eq!(
        run(&mut sm, &key(SCANCODE_KPENTER, true, None)),
        vec![
            sync("stay", 4),
            InputAction::ReturnPressed { textbox_ptr: 11 }
        ]
    );
    assert!(sm.is_text_input_active());
    assert_eq!(
        run(&mut sm, &key(SCANCODE_ESC, true, None)),
        vec![InputAction::ReleaseFocus { textbox_ptr: 11 }]
    );
    assert!(!sm.is_text_input_active());

    // multiline Enter inserts '\n'
    sm.apply_textbox_command(show_box(12, "line1", true, false));
    assert_eq!(
        run(&mut sm, &key(SCANCODE_ENTER, true, None)),
        vec![sync("line1\n", 6), pass(12, "line1\n", false, 6)]
    );

    // LuaTextChanged updates buffer and clamps cursor to a valid UTF-8 boundary
    let _ = run(&mut sm, &key(SCANCODE_HOME, true, None));
    let _ = run(&mut sm, &key(SCANCODE_RIGHT, true, None));
    sm.apply_textbox_command(TextBoxCommand::LuaTextChanged("😀".to_owned()));
    assert_eq!(
        run(&mut sm, &key(SCANCODE_RIGHT, true, None)),
        vec![sync("😀", 2)]
    );

    sm.apply_textbox_command(TextBoxCommand::Hide);
    assert!(!sm.is_text_input_active());
}
