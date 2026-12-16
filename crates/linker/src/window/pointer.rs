use super::{MouseButton, WindowEvent};

pub(crate) const BTN_LEFT: u32 = 0x110;
pub(crate) const BTN_RIGHT: u32 = 0x111;
pub(crate) const BTN_MIDDLE: u32 = 0x112;
pub(crate) const BTN_SIDE: u32 = 0x113;
pub(crate) const BTN_EXTRA: u32 = 0x114;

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
    actions: Vec<WindowEvent>,
    pub(crate) scroll_v120: Option<i32>,
    pub(crate) scroll_discrete: Option<i32>,
    pub(crate) scroll_continuous: Option<f64>,
}

impl PendingPointerFrame {
    pub(crate) fn push_motion(&mut self, x: f32, y: f32) {
        if let Some(WindowEvent::PointerMoved { x: px, y: py }) = self.actions.last_mut() {
            *px = x;
            *py = y;
        } else {
            self.actions.push(WindowEvent::PointerMoved { x, y });
        }
    }

    pub(crate) fn push_button(&mut self, button: MouseButton, pressed: bool) {
        self.actions
            .push(WindowEvent::PointerButton { button, pressed });
    }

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
        events.append(&mut self.actions);
        if let Some(delta) = self.resolve_scroll_delta() {
            events.push(WindowEvent::PointerWheel { delta });
        }
        self.scroll_v120 = None;
        self.scroll_discrete = None;
        self.scroll_continuous = None;
    }

    pub(crate) fn clear(&mut self) {
        self.actions.clear();
        self.scroll_v120 = None;
        self.scroll_discrete = None;
        self.scroll_continuous = None;
    }
}
