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
    selection_start_byte: usize,
    cursor_byte: usize,
    multiline: bool,
    manual_focus_release: bool,
    editable: bool,
}

impl ActiveTextBox {
    fn selection_range(&self) -> (usize, usize) {
        (
            self.selection_start_byte.min(self.cursor_byte),
            self.selection_start_byte.max(self.cursor_byte),
        )
    }

    fn set_collapsed_cursor(&mut self, pos: usize) {
        self.selection_start_byte = pos;
        self.cursor_byte = pos;
    }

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
        let (start, end) = self.selection_range();
        if !self.multiline && s.contains(['\r', '\n']) {
            let filtered: String = s.chars().filter(|&c| c != '\r' && c != '\n').collect();
            if filtered.is_empty() {
                return;
            }
            self.text.replace_range(start..end, &filtered);
            self.set_collapsed_cursor(start + filtered.len());
        } else {
            self.text.replace_range(start..end, s);
            self.set_collapsed_cursor(start + s.len());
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
            SCANCODE_BACKSPACE if self.editable => {
                let (start, end) = self.selection_range();
                if start != end {
                    self.text.drain(start..end);
                    self.set_collapsed_cursor(start);
                    self.emit_sync(out);
                    self.emit_pass(false, out);
                } else if self.cursor_byte > 0 {
                    let prev = prev_char_boundary(&self.text, self.cursor_byte);
                    self.text.drain(prev..self.cursor_byte);
                    self.set_collapsed_cursor(prev);
                    self.emit_sync(out);
                    self.emit_pass(false, out);
                }
            }
            SCANCODE_DELETE if self.editable => {
                let (start, end) = self.selection_range();
                if start != end {
                    self.text.drain(start..end);
                    self.set_collapsed_cursor(start);
                    self.emit_sync(out);
                    self.emit_pass(false, out);
                } else if self.cursor_byte < self.text.len() {
                    let next = next_char_boundary(&self.text, self.cursor_byte);
                    self.text.drain(self.cursor_byte..next);
                    self.set_collapsed_cursor(self.cursor_byte);
                    self.emit_sync(out);
                    self.emit_pass(false, out);
                }
            }
            SCANCODE_LEFT => {
                let (start, end) = self.selection_range();
                let pos = if start == end {
                    prev_char_boundary(&self.text, self.cursor_byte)
                } else {
                    start
                };
                self.set_collapsed_cursor(pos);
                self.emit_sync(out);
            }
            SCANCODE_RIGHT => {
                let (start, end) = self.selection_range();
                let pos = if start == end {
                    next_char_boundary(&self.text, self.cursor_byte)
                } else {
                    end
                };
                self.set_collapsed_cursor(pos);
                self.emit_sync(out);
            }
            SCANCODE_HOME => {
                self.set_collapsed_cursor(0);
                self.emit_sync(out);
            }
            SCANCODE_END => {
                self.set_collapsed_cursor(self.text.len());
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
                selection_utf16,
                multiline,
                manual_focus_release,
                editable,
            } => {
                self.next_generation = self.next_generation.wrapping_add(1).max(1);
                let (selection_start_byte, cursor_byte) = match selection_utf16 {
                    Some((start, end)) => (
                        utf16_offset_to_byte(&initial_text, start.min(end)),
                        utf16_offset_to_byte(&initial_text, start.max(end)),
                    ),
                    None => (initial_text.len(), initial_text.len()),
                };
                self.active = Some(ActiveTextBox {
                    generation: self.next_generation,
                    textbox_ptr,
                    text: initial_text,
                    selection_start_byte,
                    cursor_byte,
                    multiline,
                    manual_focus_release,
                    editable,
                });
            }
            TextBoxCommand::Hide => self.active = None,
            TextBoxCommand::LuaTextChanged {
                text: new_text,
                selection_utf16,
            } => {
                if let Some(tb) = &mut self.active {
                    tb.text = new_text;
                    if let Some((start, end)) = selection_utf16 {
                        tb.selection_start_byte = utf16_offset_to_byte(&tb.text, start.min(end));
                        tb.cursor_byte = utf16_offset_to_byte(&tb.text, start.max(end));
                    } else {
                        let clamped = tb
                            .text
                            .floor_char_boundary(tb.cursor_byte.min(tb.text.len()));
                        tb.set_collapsed_cursor(clamped);
                    }
                }
            }
        }
    }
}

pub(super) fn cursor_utf16(text: &str, cursor_byte: usize) -> i32 {
    text[..cursor_byte].encode_utf16().count() as i32
}

fn utf16_offset_to_byte(text: &str, target_utf16: usize) -> usize {
    let mut utf16 = 0;
    for (idx, ch) in text.char_indices() {
        if utf16 >= target_utf16 {
            return idx;
        }
        utf16 += ch.len_utf16();
    }
    text.len()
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
