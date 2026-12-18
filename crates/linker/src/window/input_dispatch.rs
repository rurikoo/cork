use std::time::Instant;

use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_locked_pointer_v1::{
    self, ZwpLockedPointerV1,
};
use wayland_protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_v1::{
    self, ZwpRelativePointerV1,
};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{self, ZwpTextInputV3};

use super::WindowEvent;
use super::pointer::map_linux_button;
use super::state::WaylandState;

impl Dispatch<WlSeat, ()> for WaylandState {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer) {
                if state.input.pointer.is_none() {
                    state.input.pointer = Some(seat.get_pointer(qh, ()));
                }
            } else {
                state.input.release_pointer(Some(&mut state.events));
            }

            if caps.contains(wl_seat::Capability::Keyboard) {
                if state.input.keyboard.is_none() {
                    state.input.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            } else {
                state.input.release_keyboard(Some(&mut state.events));
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for WaylandState {
    fn event(
        state: &mut Self,
        pointer: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let flush_now = pointer.version() < 5;
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
            } => {
                if !state.is_main_surface(&surface) {
                    return;
                }
                state.input.pointer_enter_serial = Some(serial);
                state.input.hide_cursor();
                state
                    .input
                    .pending_pointer
                    .push_motion(surface_x as f32, surface_y as f32);
                if flush_now {
                    state.input.pending_pointer.flush_into(&mut state.events);
                }
            }
            wl_pointer::Event::Leave { surface, .. } => {
                if !state.is_main_surface(&surface) {
                    return;
                }
                state.input.pointer_enter_serial = None;
                state.input.pending_pointer.clear();
                state.events.push(WindowEvent::PointerReset);
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state
                    .input
                    .pending_pointer
                    .push_motion(surface_x as f32, surface_y as f32);
                if flush_now {
                    state.input.pending_pointer.flush_into(&mut state.events);
                }
            }
            wl_pointer::Event::Button {
                button,
                state: btn_state,
                ..
            } => {
                if let Some(mapped) = map_linux_button(button) {
                    let pressed =
                        matches!(btn_state, WEnum::Value(wl_pointer::ButtonState::Pressed));
                    state.input.pending_pointer.push_button(mapped, pressed);
                    if flush_now {
                        state.input.pending_pointer.flush_into(&mut state.events);
                    }
                }
            }
            wl_pointer::Event::Axis { axis, value, .. } => {
                if matches!(axis, WEnum::Value(wl_pointer::Axis::VerticalScroll)) {
                    state.input.pending_pointer.add_continuous(value);
                    if flush_now {
                        state.input.pending_pointer.flush_into(&mut state.events);
                    }
                }
            }
            wl_pointer::Event::AxisDiscrete { axis, discrete } => {
                if matches!(axis, WEnum::Value(wl_pointer::Axis::VerticalScroll)) {
                    state.input.pending_pointer.add_discrete(discrete);
                }
            }
            wl_pointer::Event::AxisValue120 { axis, value120 } => {
                if matches!(axis, WEnum::Value(wl_pointer::Axis::VerticalScroll)) {
                    state.input.pending_pointer.add_v120(value120);
                }
            }
            wl_pointer::Event::Frame => {
                state.input.pending_pointer.flush_into(&mut state.events);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _keyboard: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(fmt),
                fd,
                size,
            } => {
                state.input.xkb.load_keymap_fd(fd, size, fmt);
            }
            wl_keyboard::Event::Enter { keys, .. } => {
                state.input.xkb.sync_fallback_modifiers_from_enter(&keys);
            }
            wl_keyboard::Event::Leave { .. } => {
                state.input.stop_repeat();
                state.input.xkb.clear_fallback_modifiers();
                state.input.xkb.reset_compose();
                state.events.push(WindowEvent::KeyboardReset);
            }
            wl_keyboard::Event::Key {
                key,
                state: key_state,
                ..
            } => {
                let pressed = matches!(key_state, WEnum::Value(wl_keyboard::KeyState::Pressed));
                state.input.xkb.update_fallback_modifier(key, pressed);
                let (keysym, text) = if pressed {
                    state.input.xkb.translate_key_press(key)
                } else {
                    (state.input.xkb.translate_key_release(key), None)
                };
                let modifiers = state.input.xkb.modifiers();
                state.events.push(WindowEvent::Key {
                    scancode: key,
                    keysym,
                    pressed,
                    repeat: false,
                    text,
                    modifiers,
                });
                if pressed {
                    if state.input.xkb.key_repeats(key) {
                        state.input.repeat.on_key_press(
                            key,
                            Instant::now(),
                            state.input.repeat_rate,
                            state.input.repeat_delay_ms,
                        );
                    }
                } else {
                    state.input.repeat.on_key_release(key);
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                state
                    .input
                    .xkb
                    .update_modifiers(mods_depressed, mods_latched, mods_locked, group);
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.input.repeat_rate = rate.max(0);
                state.input.repeat_delay_ms = delay.max(0);
                if state.input.repeat_rate == 0 {
                    state.input.stop_repeat();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpRelativePointerV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _rel: &ZwpRelativePointerV1,
        event: zwp_relative_pointer_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zwp_relative_pointer_v1::Event::RelativeMotion {
            dx_unaccel,
            dy_unaccel,
            ..
        } = event
            && state.input.pointer_locked
        {
            state.events.push(WindowEvent::PointerRelativeMoved {
                dx: dx_unaccel as f32,
                dy: dy_unaccel as f32,
            });
        }
    }
}

impl Dispatch<ZwpLockedPointerV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        locked: &ZwpLockedPointerV1,
        event: zwp_locked_pointer_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if state.input.locked_pointer.as_ref() != Some(locked) {
            return;
        }
        match event {
            zwp_locked_pointer_v1::Event::Locked => {
                state.input.hide_cursor();
                if !state.input.pointer_locked {
                    state.input.pointer_locked = true;
                    state.events.push(WindowEvent::PointerLockChanged(true));
                }
            }
            zwp_locked_pointer_v1::Event::Unlocked if state.input.pointer_locked => {
                state.input.pointer_locked = false;
                state.events.push(WindowEvent::PointerLockChanged(false));
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpTextInputV3, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _ti: &ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::Enter { .. } => {
                if state.input.text_input_session.is_some() {
                    state.input.enable_text_input();
                }
            }
            zwp_text_input_v3::Event::Leave { .. } => {
                state.input.pending_commit = None;
            }
            zwp_text_input_v3::Event::CommitString { text } => {
                state.input.pending_commit = text.filter(|s| !s.is_empty());
            }
            zwp_text_input_v3::Event::Done { serial } => {
                let pending = state.input.pending_commit.take();
                let session = state.input.resolve_text_input_done_serial(serial);
                if let (Some(session), Some(text)) = (session, pending) {
                    state.events.push(WindowEvent::TextCommit { session, text });
                }
            }
            _ => {}
        }
    }
}
