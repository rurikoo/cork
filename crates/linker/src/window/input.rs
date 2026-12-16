use std::time::Instant;

use wayland_client::protocol::wl_keyboard::WlKeyboard;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Proxy, QueueHandle};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    self, WpCursorShapeDeviceV1,
};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_locked_pointer_v1::ZwpLockedPointerV1;
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_pointer_constraints_v1::{
    Lifetime, ZwpPointerConstraintsV1,
};
use wayland_protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1;
use wayland_protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_v1::ZwpRelativePointerV1;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{
    ContentHint, ContentPurpose, ZwpTextInputV3,
};

use super::repeat::KeyRepeatState;
use super::state::WaylandState;
use super::xkb::XkbState;
use super::{MouseButton, WindowEvent};

pub(crate) const BTN_LEFT: u32 = 0x110;
pub(crate) const BTN_RIGHT: u32 = 0x111;
pub(crate) const BTN_MIDDLE: u32 = 0x112;
pub(crate) const BTN_SIDE: u32 = 0x113;
pub(crate) const BTN_EXTRA: u32 = 0x114;

const DEFAULT_REPEAT_RATE: i32 = 25;
const DEFAULT_REPEAT_DELAY_MS: i32 = 400;

pub(crate) fn map_linux_button(code: u32) -> Option<MouseButton> {
    match code {
        BTN_LEFT => Some(MouseButton::Left),
        BTN_RIGHT => Some(MouseButton::Right),
        BTN_MIDDLE => Some(MouseButton::Middle),
        BTN_SIDE => Some(MouseButton::Back),
        BTN_EXTRA => Some(MouseButton::Forward),
        _ => None,
    }
}

#[derive(Debug, Default)]
pub(crate) struct PendingPointerFrame {
    pub(crate) motion: Option<(f32, f32)>,
    pub(crate) buttons: Vec<(MouseButton, bool)>,
    pub(crate) scroll_v120: Option<i32>,
    pub(crate) scroll_discrete: Option<i32>,
    pub(crate) scroll_continuous: Option<f64>,
}

impl PendingPointerFrame {
    pub(crate) fn add_v120(&mut self, value120: i32) {
        self.scroll_v120 = Some(self.scroll_v120.unwrap_or(0).saturating_add(value120));
    }

    pub(crate) fn add_discrete(&mut self, discrete: i32) {
        self.scroll_discrete = Some(self.scroll_discrete.unwrap_or(0).saturating_add(discrete));
    }

    pub(crate) fn add_continuous(&mut self, value: f64) {
        self.scroll_continuous = Some(self.scroll_continuous.unwrap_or(0.0) + value);
    }

    pub(crate) fn resolve_scroll_delta(&self) -> Option<f32> {
        let delta = if let Some(v120) = self.scroll_v120 {
            -(f64::from(v120) / 120.0) as f32
        } else if let Some(discrete) = self.scroll_discrete {
            -(f64::from(discrete) as f32)
        } else {
            let continuous = self.scroll_continuous?;
            -(continuous / 15.0) as f32
        };
        (delta.is_finite() && delta != 0.0).then_some(delta)
    }

    pub(crate) fn flush_into(&mut self, events: &mut Vec<WindowEvent>) {
        if let Some((x, y)) = self.motion.take() {
            events.push(WindowEvent::PointerMoved { x, y });
        }
        for (button, pressed) in self.buttons.drain(..) {
            events.push(WindowEvent::PointerButton { button, pressed });
        }
        if let Some(delta) = self.resolve_scroll_delta() {
            events.push(WindowEvent::PointerWheel { delta });
        }
        self.scroll_v120 = None;
        self.scroll_discrete = None;
        self.scroll_continuous = None;
    }
}

#[derive(Default)]
pub(crate) struct InputState {
    pub(crate) seat: Option<WlSeat>,
    pub(crate) pointer: Option<WlPointer>,
    pub(crate) keyboard: Option<WlKeyboard>,
    pub(crate) cursor_shape_manager: Option<WpCursorShapeManagerV1>,
    pub(crate) cursor_shape_device: Option<WpCursorShapeDeviceV1>,
    pub(crate) relative_pointer_manager: Option<ZwpRelativePointerManagerV1>,
    pub(crate) relative_pointer: Option<ZwpRelativePointerV1>,
    pub(crate) pointer_constraints: Option<ZwpPointerConstraintsV1>,
    pub(crate) locked_pointer: Option<ZwpLockedPointerV1>,
    pub(crate) text_input_manager: Option<ZwpTextInputManagerV3>,
    pub(crate) text_input: Option<ZwpTextInputV3>,

    pub(crate) pending_pointer: PendingPointerFrame,
    pub(crate) pointer_enter_serial: Option<u32>,
    pub(crate) pointer_locked: bool,

    pub(crate) text_input_desired: bool,
    pub(crate) pending_commit: Option<String>,

    pub(crate) xkb: XkbState,
    pub(crate) repeat: KeyRepeatState,
    pub(crate) repeat_rate: i32,
    pub(crate) repeat_delay_ms: i32,
}

impl InputState {
    pub(crate) fn new() -> Self {
        Self {
            repeat_rate: DEFAULT_REPEAT_RATE,
            repeat_delay_ms: DEFAULT_REPEAT_DELAY_MS,
            ..Self::default()
        }
    }

    pub(crate) fn ensure_cursor_shape_device(&mut self, qh: &QueueHandle<WaylandState>) {
        if self.cursor_shape_device.is_none()
            && let (Some(mgr), Some(ptr)) = (&self.cursor_shape_manager, &self.pointer)
        {
            self.cursor_shape_device = Some(mgr.get_pointer(ptr, qh, ()));
        }
    }

    pub(crate) fn ensure_text_input(&mut self, qh: &QueueHandle<WaylandState>) {
        if self.text_input.is_none()
            && let (Some(mgr), Some(seat)) = (&self.text_input_manager, &self.seat)
        {
            self.text_input = Some(mgr.get_text_input(seat, qh, ()));
        }
    }

    pub(crate) fn apply_cursor_visibility(&self) {
        let Some(serial) = self.pointer_enter_serial else {
            return;
        };
        if self.pointer_locked {
            if let Some(ref pointer) = self.pointer {
                pointer.set_cursor(serial, None, 0, 0);
            }
        } else if let Some(ref device) = self.cursor_shape_device {
            device.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
        }
    }

    pub(crate) fn set_pointer_locked(
        &mut self,
        locked: bool,
        surface: Option<&WlSurface>,
        qh: &QueueHandle<WaylandState>,
    ) {
        if locked {
            if self.pointer_locked {
                return;
            }
            let (Some(constraints), Some(surface), Some(pointer)) =
                (&self.pointer_constraints, surface, &self.pointer)
            else {
                return;
            };
            self.locked_pointer = Some(constraints.lock_pointer(
                surface,
                pointer,
                None,
                Lifetime::Persistent,
                qh,
                (),
            ));
            self.pointer_locked = true;
            if self.relative_pointer.is_none()
                && let Some(ref rel_mgr) = self.relative_pointer_manager
            {
                self.relative_pointer = Some(rel_mgr.get_relative_pointer(pointer, qh, ()));
            }
            self.apply_cursor_visibility();
        } else {
            if !self.pointer_locked && self.locked_pointer.is_none() {
                return;
            }
            if let Some(lp) = self.locked_pointer.take() {
                lp.destroy();
            }
            if let Some(rp) = self.relative_pointer.take() {
                rp.destroy();
            }
            self.pointer_locked = false;
            self.apply_cursor_visibility();
        }
    }

    pub(crate) fn set_text_input_active(&mut self, active: bool, qh: &QueueHandle<WaylandState>) {
        self.ensure_text_input(qh);
        if self.text_input_desired == active {
            return;
        }
        self.text_input_desired = active;
        if active {
            self.enable_text_input();
        } else {
            self.pending_commit = None;
            if let Some(ref ti) = self.text_input {
                ti.disable();
                ti.commit();
            }
        }
    }

    pub(crate) fn enable_text_input(&self) {
        if let Some(ref ti) = self.text_input {
            ti.enable();
            ti.set_content_type(ContentHint::None, ContentPurpose::Normal);
            ti.commit();
        }
    }

    pub(crate) fn stop_repeat(&mut self) {
        self.repeat.stop();
    }

    pub(crate) fn tick_repeat(&mut self, now: Instant) -> Vec<WindowEvent> {
        let scancodes = self.repeat.tick(now, self.repeat_rate);
        let modifiers = self.xkb.modifiers();
        scancodes
            .into_iter()
            .map(|scancode| {
                let (keysym, text) = self.xkb.translate_key(scancode);
                WindowEvent::Key {
                    scancode,
                    keysym,
                    pressed: true,
                    repeat: true,
                    text,
                    modifiers,
                }
            })
            .collect()
    }

    pub(crate) fn release_pointer(&mut self) {
        if let Some(lp) = self.locked_pointer.take() {
            lp.destroy();
        }
        if let Some(rp) = self.relative_pointer.take() {
            rp.destroy();
        }
        if let Some(dev) = self.cursor_shape_device.take() {
            dev.destroy();
        }
        if let Some(ptr) = self.pointer.take()
            && ptr.version() >= 3
        {
            ptr.release();
        }
        self.pointer_enter_serial = None;
        self.pointer_locked = false;
    }

    pub(crate) fn release_keyboard(&mut self) {
        self.stop_repeat();
        self.xkb.clear_fallback_modifiers();
        if let Some(kb) = self.keyboard.take()
            && kb.version() >= 3
        {
            kb.release();
        }
    }

    pub(crate) fn destroy(&mut self) {
        self.release_pointer();
        self.release_keyboard();
        if let Some(ti) = self.text_input.take() {
            ti.destroy();
        }
        if let Some(seat) = self.seat.take()
            && seat.version() >= 5
        {
            seat.release();
        }
        if let Some(mgr) = self.cursor_shape_manager.take() {
            mgr.destroy();
        }
        if let Some(mgr) = self.relative_pointer_manager.take() {
            mgr.destroy();
        }
        if let Some(mgr) = self.pointer_constraints.take() {
            mgr.destroy();
        }
        if let Some(mgr) = self.text_input_manager.take() {
            mgr.destroy();
        }
    }
}
