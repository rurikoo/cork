use jni::roblox::TextBoxCommand;
use linker::window::{KeyModifiers, MouseButton, WindowEvent};

use super::keymap::evdev_to_android_keycode;
use super::textbox::TextBoxSession;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum InputAction {
    MouseMove {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    MouseButton {
        x: f32,
        y: f32,
        pressed: bool,
        button: i32,
    },
    MouseWheel {
        x: f32,
        y: f32,
        delta: f32,
    },
    KeyEvent {
        pressed: bool,
        scancode: i32,
        keycode: i32,
        repeat: bool,
    },
    SyncText {
        text: String,
        cursor_utf16: i32,
    },
    PassText {
        textbox_ptr: i64,
        text: String,
        enter_pressed: bool,
        cursor_utf16: i32,
    },
    ReturnPressed {
        textbox_ptr: i64,
    },
    ReleaseFocus {
        textbox_ptr: i64,
    },
}

#[derive(Debug, Default)]
struct PointerState {
    x: f32,
    y: f32,
    has_position: bool,
    locked: bool,
    pressed_buttons: Vec<MouseButton>,
}

impl PointerState {
    fn emit_button(&self, button: MouseButton, pressed: bool, out: &mut Vec<InputAction>) {
        out.push(InputAction::MouseButton {
            x: self.x,
            y: self.y,
            pressed,
            button: map_mouse_button(button),
        });
    }
}

#[derive(Debug, Default)]
pub(super) struct InputStateMachine {
    pointer: PointerState,
    pressed_keys: Vec<(u32, i32)>,
    textbox_pressed_key: Option<(u32, u64)>,
    textbox: TextBoxSession,
}

impl InputStateMachine {
    pub(super) fn set_pointer_locked(&mut self, locked: bool) {
        self.pointer.locked = locked;
    }

    pub(super) fn text_input_session(&self) -> Option<u64> {
        self.textbox.session_id()
    }

    pub(super) fn apply_textbox_command(&mut self, cmd: TextBoxCommand) {
        self.textbox.apply(cmd);
    }

    pub(super) fn handle_window_event(&mut self, event: &WindowEvent, out: &mut Vec<InputAction>) {
        match event {
            WindowEvent::PointerMoved { x, y } if !self.pointer.locked => {
                let (dx, dy) = if self.pointer.has_position {
                    (*x - self.pointer.x, *y - self.pointer.y)
                } else {
                    (0.0, 0.0)
                };
                self.pointer.x = *x;
                self.pointer.y = *y;
                self.pointer.has_position = true;
                out.push(InputAction::MouseMove {
                    x: *x,
                    y: *y,
                    dx,
                    dy,
                });
            }
            WindowEvent::PointerRelativeMoved { dx, dy } if self.pointer.locked => {
                out.push(InputAction::MouseMove {
                    x: self.pointer.x,
                    y: self.pointer.y,
                    dx: *dx,
                    dy: *dy,
                });
            }
            WindowEvent::PointerLockChanged(locked) => {
                self.pointer.locked = *locked;
            }
            WindowEvent::PointerButton { button, pressed } => {
                if *pressed {
                    if !self.pointer.pressed_buttons.contains(button) {
                        self.pointer.pressed_buttons.push(*button);
                        self.pointer.emit_button(*button, true, out);
                    }
                } else if let Some(pos) = self
                    .pointer
                    .pressed_buttons
                    .iter()
                    .position(|b| b == button)
                {
                    self.pointer.pressed_buttons.remove(pos);
                    self.pointer.emit_button(*button, false, out);
                }
            }
            WindowEvent::PointerWheel { delta } => {
                out.push(InputAction::MouseWheel {
                    x: self.pointer.x.max(0.0),
                    y: self.pointer.y.max(0.0),
                    delta: *delta,
                });
            }
            WindowEvent::PointerReset => {
                self.release_held_buttons(out);
                self.pointer.has_position = false;
            }
            WindowEvent::KeyboardReset => self.release_held_keys(out),
            WindowEvent::FocusChanged(false) => {
                self.release_held_buttons(out);
                self.release_held_keys(out);
            }
            WindowEvent::TextCommit { session, text } => {
                self.textbox.insert_committed(*session, text, out);
            }
            WindowEvent::Key {
                scancode,
                pressed,
                repeat,
                text,
                modifiers,
                ..
            } => self.handle_key(
                *scancode,
                *pressed,
                *repeat,
                text.as_deref(),
                *modifiers,
                out,
            ),
            _ => {}
        }
    }

    fn release_held_buttons(&mut self, out: &mut Vec<InputAction>) {
        let held = std::mem::take(&mut self.pointer.pressed_buttons);
        for button in held {
            self.pointer.emit_button(button, false, out);
        }
    }

    fn release_held_keys(&mut self, out: &mut Vec<InputAction>) {
        self.textbox_pressed_key = None;
        for (scancode, keycode) in self.pressed_keys.drain(..) {
            emit_key(out, false, scancode, keycode, false);
        }
    }

    fn handle_key(
        &mut self,
        scancode: u32,
        pressed: bool,
        repeat: bool,
        text: Option<&str>,
        modifiers: KeyModifiers,
        out: &mut Vec<InputAction>,
    ) {
        if let Some(session) = self.textbox.session_id() {
            if pressed {
                if repeat {
                    if self.textbox_pressed_key != Some((scancode, session)) {
                        return;
                    }
                } else {
                    self.textbox_pressed_key = Some((scancode, session));
                }
                if !modifiers.ctrl && !modifiers.alt && !modifiers.logo {
                    self.textbox.on_key_press(scancode, text, out);
                }
            } else {
                if self
                    .textbox_pressed_key
                    .is_some_and(|(sc, _)| sc == scancode)
                {
                    self.textbox_pressed_key = None;
                }
                if let Some(pos) = self.pressed_keys.iter().position(|&(sc, _)| sc == scancode) {
                    let (sc, keycode) = self.pressed_keys.remove(pos);
                    emit_key(out, false, sc, keycode, false);
                }
            }
            return;
        }

        if !pressed
            && self
                .textbox_pressed_key
                .is_some_and(|(sc, _)| sc == scancode)
        {
            self.textbox_pressed_key = None;
        }
        let Some(keycode) = evdev_to_android_keycode(scancode) else {
            return;
        };
        if pressed {
            let held = self.pressed_keys.iter().any(|&(sc, _)| sc == scancode);
            if repeat && !held {
                return;
            }
            if !held {
                self.pressed_keys.push((scancode, keycode));
            }
            emit_key(out, true, scancode, keycode, repeat);
        } else if let Some(pos) = self.pressed_keys.iter().position(|&(sc, _)| sc == scancode) {
            self.pressed_keys.remove(pos);
            emit_key(out, false, scancode, keycode, repeat);
        }
    }
}

fn emit_key(out: &mut Vec<InputAction>, pressed: bool, scancode: u32, keycode: i32, repeat: bool) {
    out.push(InputAction::KeyEvent {
        pressed,
        scancode: scancode as i32,
        keycode,
        repeat,
    });
}

pub(super) fn map_mouse_button(button: MouseButton) -> i32 {
    match button {
        MouseButton::Left => 0,
        MouseButton::Right => 1,
        MouseButton::Middle => 3,
        MouseButton::Back => 7,
        MouseButton::Forward => 15,
    }
}
