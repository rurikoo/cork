use jni::roblox::TextBoxCommand;

use super::input_state::InputAction;
use super::keymap::{
    SCANCODE_BACKSPACE, SCANCODE_DELETE, SCANCODE_END, SCANCODE_ENTER, SCANCODE_ESC, SCANCODE_HOME,
    SCANCODE_KPENTER, SCANCODE_LEFT, SCANCODE_RIGHT,
};

#[derive(Debug)]
struct ActiveTextBox {
    generation: u64,
    textbox_ptr: i64,
    text: String,
    cursor_byte: usize,
    multiline: bool,
    manual_focus_release: bool,
    editable: bool,
}

impl ActiveTextBox {
    fn cursor_utf16(&self) -> i32 {
        cursor_utf16(&self.text, self.cursor_byte)
    }

    fn emit_sync(&self, out: &mut Vec<InputAction>) {
        out.push(InputAction::SyncText {
            text: self.text.clone(),
            cursor_utf16: self.cursor_utf16(),
        });
    }

    fn emit_pass(&self, enter_pressed: bool, out: &mut Vec<InputAction>) {
        out.push(InputAction::PassText {
            textbox_ptr: self.textbox_ptr,
            text: self.text.clone(),
            enter_pressed,
            cursor_utf16: self.cursor_utf16(),
        });
    }

    fn insert_str(&mut self, s: &str, out: &mut Vec<InputAction>) {
        if !self.editable || s.is_empty() {
            return;
        }
        if !self.multiline && s.contains(['\r', '\n']) {
            let filtered: String = s.chars().filter(|&c| c != '\r' && c != '\n').collect();
            if filtered.is_empty() {
                return;
            }
            self.text.insert_str(self.cursor_byte, &filtered);
            self.cursor_byte += filtered.len();
        } else {
            self.text.insert_str(self.cursor_byte, s);
            self.cursor_byte += s.len();
        }
        self.emit_sync(out);
        self.emit_pass(false, out);
    }

    /// handle a pressed key; returns `true` when the textbox should deactivate
    fn on_key_press(
        &mut self,
        scancode: u32,
        text: Option<&str>,
        out: &mut Vec<InputAction>,
    ) -> bool {
        match scancode {
            SCANCODE_ESC => {
                out.push(InputAction::ReleaseFocus {
                    textbox_ptr: self.textbox_ptr,
                });
                return true;
            }
            SCANCODE_ENTER | SCANCODE_KPENTER => {
                if self.multiline && self.editable {
                    self.insert_str("\n", out);
                } else {
                    self.emit_sync(out);
                    out.push(InputAction::ReturnPressed {
                        textbox_ptr: self.textbox_ptr,
                    });
                    if !self.manual_focus_release {
                        self.emit_pass(true, out);
                        return true;
                    }
                }
            }
            SCANCODE_BACKSPACE if self.editable && self.cursor_byte > 0 => {
                let prev = prev_char_boundary(&self.text, self.cursor_byte);
                self.text.drain(prev..self.cursor_byte);
                self.cursor_byte = prev;
                self.emit_sync(out);
                self.emit_pass(false, out);
            }
            SCANCODE_DELETE if self.editable && self.cursor_byte < self.text.len() => {
                let next = next_char_boundary(&self.text, self.cursor_byte);
                self.text.drain(self.cursor_byte..next);
                self.emit_sync(out);
                self.emit_pass(false, out);
            }
            SCANCODE_LEFT => {
                self.cursor_byte = prev_char_boundary(&self.text, self.cursor_byte);
                self.emit_sync(out);
            }
            SCANCODE_RIGHT => {
                self.cursor_byte = next_char_boundary(&self.text, self.cursor_byte);
                self.emit_sync(out);
            }
            SCANCODE_HOME => {
                self.cursor_byte = 0;
                self.emit_sync(out);
            }
            SCANCODE_END => {
                self.cursor_byte = self.text.len();
                self.emit_sync(out);
            }
            SCANCODE_BACKSPACE | SCANCODE_DELETE => {}
            _ => {
                if let Some(s) = text {
                    self.insert_str(s, out);
                }
            }
        }
        false
    }
}

#[derive(Debug, Default)]
pub(super) struct TextBoxSession {
    next_generation: u64,
    active: Option<ActiveTextBox>,
}

impl TextBoxSession {
    pub(super) fn session_id(&self) -> Option<u64> {
        self.active.as_ref().map(|tb| tb.generation)
    }

    pub(super) fn insert_committed(&mut self, session: u64, s: &str, out: &mut Vec<InputAction>) {
        if let Some(tb) = &mut self.active
            && tb.generation == session
        {
            tb.insert_str(s, out);
        }
    }

    pub(super) fn on_key_press(
        &mut self,
        scancode: u32,
        text: Option<&str>,
        out: &mut Vec<InputAction>,
    ) {
        if let Some(tb) = &mut self.active
            && tb.on_key_press(scancode, text, out)
        {
            self.active = None;
        }
    }

    pub(super) fn apply(&mut self, cmd: TextBoxCommand) {
        match cmd {
            TextBoxCommand::Show {
                textbox_ptr,
                use_overlay: _,
                initial_text,
                multiline,
                manual_focus_release,
                editable,
            } => {
                self.next_generation = self.next_generation.wrapping_add(1).max(1);
                let cursor_byte = initial_text.len();
                self.active = Some(ActiveTextBox {
                    generation: self.next_generation,
                    textbox_ptr,
                    text: initial_text,
                    cursor_byte,
                    multiline,
                    manual_focus_release,
                    editable,
                });
            }
            TextBoxCommand::Hide => self.active = None,
            TextBoxCommand::LuaTextChanged(new_text) => {
                if let Some(tb) = &mut self.active {
                    tb.text = new_text;
                    tb.cursor_byte = tb
                        .text
                        .floor_char_boundary(tb.cursor_byte.min(tb.text.len()));
                }
            }
        }
    }
}

pub(super) fn cursor_utf16(text: &str, cursor_byte: usize) -> i32 {
    text[..cursor_byte].encode_utf16().count() as i32
}

fn prev_char_boundary(text: &str, cursor_byte: usize) -> usize {
    text[..cursor_byte]
        .char_indices()
        .next_back()
        .map_or(0, |(idx, _)| idx)
}

fn next_char_boundary(text: &str, cursor_byte: usize) -> usize {
    text[cursor_byte..]
        .chars()
        .next()
        .map_or(cursor_byte, |ch| cursor_byte + ch.len_utf8())
}
