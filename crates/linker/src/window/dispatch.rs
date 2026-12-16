use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::{self, WlSurface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_pointer_constraints_v1::ZwpPointerConstraintsV1;
use wayland_protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_decoration_manager_v1::ZxdgDecorationManagerV1;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1;
use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::client::xdg_toplevel::{self, XdgToplevel};
use wayland_protocols::xdg::shell::client::xdg_wm_base::{self, XdgWmBase};

use super::WindowEvent;
use super::state::{ConfigureState, OutputEntry, WaylandState};

delegate_noop!(WaylandState: ignore WlCompositor);
delegate_noop!(WaylandState: ignore WlShm);
delegate_noop!(WaylandState: ignore WlShmPool);
delegate_noop!(WaylandState: ignore WlBuffer);
delegate_noop!(WaylandState: ignore ZxdgDecorationManagerV1);
delegate_noop!(WaylandState: ignore ZxdgToplevelDecorationV1);
delegate_noop!(WaylandState: ignore WpViewporter);
delegate_noop!(WaylandState: ignore WpViewport);
delegate_noop!(WaylandState: ignore WpFractionalScaleManagerV1);
delegate_noop!(WaylandState: ignore WpCursorShapeManagerV1);
delegate_noop!(WaylandState: ignore ZwpRelativePointerManagerV1);
delegate_noop!(WaylandState: ignore ZwpPointerConstraintsV1);
delegate_noop!(WaylandState: ignore ZwpTextInputManagerV3);

impl Dispatch<WlRegistry, ()> for WaylandState {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "wl_compositor" if state.compositor.is_none() => {
                    state.compositor = Some(registry.bind(name, version.min(6), qh, ()));
                }
                "wl_shm" if state.shm.is_none() => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "xdg_wm_base" if state.wm_base.is_none() => {
                    state.wm_base = Some(registry.bind(name, version.min(6), qh, ()));
                }
                "wl_output" => {
                    let output = registry.bind(name, version.min(4), qh, name);
                    state.outputs.insert(name, OutputEntry { output, scale: 1 });
                }
                "zxdg_decoration_manager_v1" if state.decoration_manager.is_none() => {
                    state.decoration_manager = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "wp_viewporter" if state.viewporter.is_none() => {
                    state.viewporter = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "wp_fractional_scale_manager_v1" if state.fractional_scale_manager.is_none() => {
                    state.fractional_scale_manager =
                        Some(registry.bind(name, version.min(1), qh, ()));
                }
                "wl_seat" if state.input.seat.is_none() => {
                    state.input.seat = Some(registry.bind(name, version.min(9), qh, ()));
                    state.input.ensure_text_input(qh);
                }
                "wp_cursor_shape_manager_v1" if state.input.cursor_shape_manager.is_none() => {
                    state.input.cursor_shape_manager =
                        Some(registry.bind(name, version.min(1), qh, ()));
                    state.input.ensure_cursor_shape_device(qh);
                }
                "zwp_relative_pointer_manager_v1"
                    if state.input.relative_pointer_manager.is_none() =>
                {
                    state.input.relative_pointer_manager =
                        Some(registry.bind(name, version.min(1), qh, ()));
                }
                "zwp_pointer_constraints_v1" if state.input.pointer_constraints.is_none() => {
                    state.input.pointer_constraints =
                        Some(registry.bind(name, version.min(1), qh, ()));
                }
                "zwp_text_input_manager_v3" if state.input.text_input_manager.is_none() => {
                    state.input.text_input_manager =
                        Some(registry.bind(name, version.min(1), qh, ()));
                    state.input.ensure_text_input(qh);
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(entry) = state.outputs.remove(&name) {
                    let id = entry.output.id();
                    let was_entered = state.entered_outputs.contains(&id);
                    state.entered_outputs.retain(|x| *x != id);
                    if entry.output.version() >= 3 {
                        entry.output.release();
                    }
                    if was_entered && state.is_configured() {
                        state.apply_geometry(true);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, u32> for WaylandState {
    fn event(
        state: &mut Self,
        _output: &WlOutput,
        event: wl_output::Event,
        name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Scale { factor } = event
            && let Some(entry) = state.outputs.get_mut(name)
        {
            let next = factor.max(1);
            if entry.scale != next {
                entry.scale = next;
                let entered = state.entered_outputs.contains(&entry.output.id());
                if entered && state.is_configured() {
                    state.apply_geometry(true);
                }
            }
        }
    }
}

impl Dispatch<WlSurface, ()> for WaylandState {
    fn event(
        state: &mut Self,
        surface: &WlSurface,
        event: wl_surface::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if !state.is_main_surface(surface) {
            return;
        }
        match event {
            wl_surface::Event::Enter { output } => {
                let id = output.id();
                if !state.entered_outputs.contains(&id) {
                    state.entered_outputs.push(id);
                    if state.is_configured() {
                        state.apply_geometry(true);
                    }
                }
            }
            wl_surface::Event::Leave { output } => {
                let id = output.id();
                let before = state.entered_outputs.len();
                state.entered_outputs.retain(|x| *x != id);
                if state.entered_outputs.len() != before && state.is_configured() {
                    state.apply_geometry(true);
                }
            }
            wl_surface::Event::PreferredBufferScale { factor } if factor > 0 => {
                state.preferred_buffer_scale = Some(factor);
                if state.is_configured() {
                    state.apply_geometry(true);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgWmBase, ()> for WaylandState {
    fn event(
        _state: &mut Self,
        wm_base: &XdgWmBase,
        event: xdg_wm_base::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for WaylandState {
    fn event(
        state: &mut Self,
        xdg_surface: &XdgSurface,
        event: xdg_surface::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
            state.logical_width = state.pending_logical_width.max(1);
            state.logical_height = state.pending_logical_height.max(1);

            match state.configure_state {
                ConfigureState::Configured { focused } => {
                    if focused != state.pending_activated {
                        state.configure_state = ConfigureState::Configured {
                            focused: state.pending_activated,
                        };
                        if !state.pending_activated {
                            state.input.stop_repeat();
                            state.input.xkb.reset_compose();
                        }
                        state
                            .events
                            .push(WindowEvent::FocusChanged(state.pending_activated));
                    }
                    state.apply_geometry(true);
                }
                ConfigureState::PendingInitial => {
                    state.configure_state = ConfigureState::Configured {
                        focused: state.pending_activated,
                    };
                }
            }
        }
    }
}

impl Dispatch<XdgToplevel, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _toplevel: &XdgToplevel,
        event: xdg_toplevel::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } => {
                if width > 0 {
                    state.pending_logical_width = width;
                }
                if height > 0 {
                    state.pending_logical_height = height;
                }
                state.pending_activated = states.as_chunks::<4>().0.iter().any(|&chunk| {
                    u32::from_ne_bytes(chunk) == xdg_toplevel::State::Activated as u32
                });
            }
            xdg_toplevel::Event::Close => {
                state.events.push(WindowEvent::CloseRequested);
            }
            _ => {}
        }
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _fs: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && scale > 0
        {
            state.preferred_fractional_scale_120 = Some(scale);
            if state.is_configured() {
                state.apply_geometry(true);
            }
        }
    }
}
