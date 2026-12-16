use std::time::Instant;

use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_keyboard::WlKeyboard;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_shm::WlShm;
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

use super::WindowEvent;
use super::cursor::FallbackCursor;
use super::pointer::PendingPointerFrame;
use super::repeat::KeyRepeatState;
use super::state::WaylandState;
use super::xkb::XkbState;

const DEFAULT_REPEAT_RATE: i32 = 25;
const DEFAULT_REPEAT_DELAY_MS: i32 = 400;

#[derive(Default)]
pub(crate) struct InputState {
    pub(crate) seat: Option<WlSeat>,
    pub(crate) pointer: Option<WlPointer>,
    pub(crate) keyboard: Option<WlKeyboard>,
    pub(crate) cursor_shape_manager: Option<WpCursorShapeManagerV1>,
    pub(crate) cursor_shape_device: Option<WpCursorShapeDeviceV1>,
    pub(crate) fallback_cursor: Option<FallbackCursor>,
    pub(crate) relative_pointer_manager: Option<ZwpRelativePointerManagerV1>,
    pub(crate) relative_pointer: Option<ZwpRelativePointerV1>,
    pub(crate) pointer_constraints: Option<ZwpPointerConstraintsV1>,
    pub(crate) locked_pointer: Option<ZwpLockedPointerV1>,
    pub(crate) text_input_manager: Option<ZwpTextInputManagerV3>,
    pub(crate) text_input: Option<ZwpTextInputV3>,

    pub(crate) pending_pointer: PendingPointerFrame,
    pub(crate) pointer_enter_serial: Option<u32>,
    pub(crate) pointer_locked: bool,

    pub(crate) text_input_session: Option<u64>,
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

    pub(crate) fn apply_cursor_visibility(
        &mut self,
        compositor: Option<&WlCompositor>,
        shm: Option<&WlShm>,
        qh: &QueueHandle<WaylandState>,
    ) {
        let Some(serial) = self.pointer_enter_serial else {
            return;
        };
        if self.pointer_locked {
            if let Some(ref pointer) = self.pointer {
                pointer.set_cursor(serial, None, 0, 0);
            }
        } else if let Some(ref device) = self.cursor_shape_device {
            device.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
        } else if let Some(ref pointer) = self.pointer {
            if self.fallback_cursor.is_none()
                && let (Some(compositor), Some(shm)) = (compositor, shm)
            {
                self.fallback_cursor = FallbackCursor::new(compositor, shm, qh);
            }
            if let Some(ref cursor) = self.fallback_cursor {
                pointer.set_cursor(serial, Some(cursor.surface()), 0, 0);
            }
        }
    }

    pub(crate) fn set_pointer_locked(
        &mut self,
        locked: bool,
        surface: Option<&WlSurface>,
        compositor: Option<&WlCompositor>,
        shm: Option<&WlShm>,
        qh: &QueueHandle<WaylandState>,
    ) -> bool {
        if locked {
            if self.pointer_locked {
                return true;
            }
            let (Some(constraints), Some(rel_mgr), Some(surface), Some(pointer)) = (
                &self.pointer_constraints,
                &self.relative_pointer_manager,
                surface,
                &self.pointer,
            ) else {
                return false;
            };
            self.locked_pointer = Some(constraints.lock_pointer(
                surface,
                pointer,
                None,
                Lifetime::Persistent,
                qh,
                (),
            ));
            self.relative_pointer = Some(rel_mgr.get_relative_pointer(pointer, qh, ()));
            self.pointer_locked = true;
            self.apply_cursor_visibility(compositor, shm, qh);
            true
        } else {
            if !self.pointer_locked
                && self.locked_pointer.is_none()
                && self.relative_pointer.is_none()
            {
                return false;
            }
            if let Some(lp) = self.locked_pointer.take() {
                lp.destroy();
            }
            if let Some(rp) = self.relative_pointer.take() {
                rp.destroy();
            }
            self.pointer_locked = false;
            self.apply_cursor_visibility(compositor, shm, qh);
            false
        }
    }

    pub(crate) fn set_text_input_active(
        &mut self,
        session: Option<u64>,
        qh: &QueueHandle<WaylandState>,
    ) {
        self.ensure_text_input(qh);
        if self.text_input_session == session {
            return;
        }
        let prev = self.text_input_session;
        self.text_input_session = session;
        match (prev, session) {
            (Some(_), Some(_)) => {
                self.pending_commit = None;
                if let Some(ref ti) = self.text_input {
                    ti.disable();
                    ti.enable();
                    ti.set_content_type(ContentHint::None, ContentPurpose::Normal);
                    ti.commit();
                }
            }
            (None, Some(_)) => {
                self.enable_text_input();
            }
            (_, None) => {
                self.pending_commit = None;
                if let Some(ref ti) = self.text_input {
                    ti.disable();
                    ti.commit();
                }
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
                let (keysym, text) = self.xkb.translate_key_press(scancode);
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

    pub(crate) fn release_pointer(&mut self, events: Option<&mut Vec<WindowEvent>>) {
        let had_pointer = self.pointer.is_some() || self.pointer_enter_serial.is_some();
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
        self.pending_pointer.clear();
        self.pointer_enter_serial = None;
        self.pointer_locked = false;
        if had_pointer && let Some(events) = events {
            events.push(WindowEvent::PointerReset);
        }
    }

    pub(crate) fn release_keyboard(&mut self, events: Option<&mut Vec<WindowEvent>>) {
        let had_keyboard = self.keyboard.is_some();
        self.stop_repeat();
        self.xkb.clear_fallback_modifiers();
        self.xkb.reset_compose();
        if let Some(kb) = self.keyboard.take()
            && kb.version() >= 3
        {
            kb.release();
        }
        if had_keyboard && let Some(events) = events {
            events.push(WindowEvent::KeyboardReset);
        }
    }

    pub(crate) fn destroy(&mut self) {
        self.release_pointer(None);
        self.release_keyboard(None);
        if let Some(cursor) = self.fallback_cursor.take() {
            cursor.destroy();
        }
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
