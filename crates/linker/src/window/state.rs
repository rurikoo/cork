use std::collections::HashMap;
use std::sync::Arc;

use jni::WindowMetrics;
use wayland_client::backend::ObjectId;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Proxy, QueueHandle};
use wayland_egl::WlEglSurface;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_decoration_manager_v1::ZxdgDecorationManagerV1;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1;
use wayland_protocols::xdg::shell::client::xdg_surface::XdgSurface;
use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
use wayland_protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;

use super::WindowEvent;
use super::input::InputState;

pub(super) const APP_ID: &str = "owo.cork.shell";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScaleMode {
    Fractional { scale_120: u32 },
    Integer { scale: i32 },
}

pub(super) fn compute_physical_metrics(
    logical_width: i32,
    logical_height: i32,
    mode: ScaleMode,
) -> (i32, i32, f32) {
    let lw = logical_width.max(1);
    let lh = logical_height.max(1);
    match mode {
        ScaleMode::Fractional { scale_120 } if scale_120 > 0 => {
            let dpi_scale = (f64::from(scale_120) / 120.0) as f32;
            // wp_fractional_scale_v1 rounds buffer sizes half away from zero
            let phys_w = ((i64::from(lw) * i64::from(scale_120) + 60) / 120).max(1) as i32;
            let phys_h = ((i64::from(lh) * i64::from(scale_120) + 60) / 120).max(1) as i32;
            (phys_w, phys_h, dpi_scale)
        }
        ScaleMode::Integer { scale } => {
            let s = scale.max(1);
            (
                lw.saturating_mul(s).max(1),
                lh.saturating_mul(s).max(1),
                f64::from(s) as f32,
            )
        }
        ScaleMode::Fractional { .. } => (lw, lh, 1.0),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConfigureState {
    PendingInitial,
    Configured { focused: bool },
}

pub(super) struct OutputEntry {
    pub(super) output: WlOutput,
    pub(super) scale: i32,
}

pub(super) struct WaylandState {
    pub(super) egl_surface: Option<WlEglSurface>,
    pub(super) decoration: Option<ZxdgToplevelDecorationV1>,
    pub(super) fractional_scale: Option<WpFractionalScaleV1>,
    pub(super) viewport: Option<WpViewport>,
    pub(super) xdg_toplevel: Option<XdgToplevel>,
    pub(super) xdg_surface: Option<XdgSurface>,
    pub(super) wl_surface: Option<WlSurface>,

    pub(super) fractional_scale_manager: Option<WpFractionalScaleManagerV1>,
    pub(super) viewporter: Option<WpViewporter>,
    pub(super) decoration_manager: Option<ZxdgDecorationManagerV1>,
    pub(super) wm_base: Option<XdgWmBase>,
    pub(super) compositor: Option<WlCompositor>,
    pub(super) shm: Option<WlShm>,
    pub(super) outputs: HashMap<u32, OutputEntry>,
    pub(super) entered_outputs: Vec<ObjectId>,

    pub(super) logical_width: i32,
    pub(super) logical_height: i32,
    pub(super) pending_logical_width: i32,
    pub(super) pending_logical_height: i32,
    pub(super) preferred_fractional_scale_120: Option<u32>,
    pub(super) preferred_buffer_scale: Option<i32>,
    pub(super) viewport_destination_active: bool,

    pub(super) configure_state: ConfigureState,
    pub(super) pending_activated: bool,

    pub(super) metrics: Arc<WindowMetrics>,
    pub(super) events: Vec<WindowEvent>,
    pub(super) input: InputState,
}

impl WaylandState {
    pub(super) fn new(initial_width: i32, initial_height: i32) -> Self {
        let w = initial_width.max(1);
        let h = initial_height.max(1);
        Self {
            egl_surface: None,
            decoration: None,
            fractional_scale: None,
            viewport: None,
            xdg_toplevel: None,
            xdg_surface: None,
            wl_surface: None,
            fractional_scale_manager: None,
            viewporter: None,
            decoration_manager: None,
            wm_base: None,
            compositor: None,
            shm: None,
            outputs: HashMap::new(),
            entered_outputs: Vec::new(),
            logical_width: w,
            logical_height: h,
            pending_logical_width: w,
            pending_logical_height: h,
            preferred_fractional_scale_120: None,
            preferred_buffer_scale: None,
            viewport_destination_active: false,
            configure_state: ConfigureState::PendingInitial,
            pending_activated: false,
            metrics: Arc::new(WindowMetrics::new(w, h, 1.0)),
            events: Vec::new(),
            input: InputState::new(),
        }
    }

    pub(super) fn is_configured(&self) -> bool {
        matches!(self.configure_state, ConfigureState::Configured { .. })
    }

    pub(super) fn is_main_surface(&self, surface: &WlSurface) -> bool {
        self.wl_surface
            .as_ref()
            .is_some_and(|s| s.id() == surface.id())
    }

    pub(super) fn apply_cursor_visibility(&mut self, qh: &QueueHandle<Self>) {
        self.input
            .apply_cursor_visibility(self.compositor.as_ref(), self.shm.as_ref(), qh);
    }

    fn effective_scale_mode(&self) -> ScaleMode {
        if self.viewport.is_some()
            && let Some(scale_120) = self.preferred_fractional_scale_120
            && scale_120 > 0
        {
            return ScaleMode::Fractional { scale_120 };
        }
        if let Some(scale) = self.preferred_buffer_scale
            && scale > 0
        {
            return ScaleMode::Integer { scale };
        }
        let output_scale = self
            .outputs
            .values()
            .filter(|entry| self.entered_outputs.contains(&entry.output.id()))
            .map(|entry| entry.scale)
            .max()
            .unwrap_or(1)
            .max(1);
        ScaleMode::Integer {
            scale: output_scale,
        }
    }

    fn apply_surface_scale(&mut self, mode: ScaleMode) {
        let Some(ref surface) = self.wl_surface else {
            return;
        };
        match mode {
            ScaleMode::Fractional { .. } => {
                if surface.version() >= 3 {
                    surface.set_buffer_scale(1);
                }
                if let Some(ref viewport) = self.viewport {
                    viewport.set_destination(self.logical_width, self.logical_height);
                    self.viewport_destination_active = true;
                }
            }
            ScaleMode::Integer { scale } => {
                if self.viewport_destination_active
                    && let Some(ref viewport) = self.viewport
                {
                    viewport.set_destination(-1, -1);
                    self.viewport_destination_active = false;
                }
                if surface.version() >= 3 {
                    surface.set_buffer_scale(scale.max(1));
                }
            }
        }
    }

    pub(super) fn apply_geometry(&mut self, emit_event: bool) -> (i32, i32, f32) {
        let mode = self.effective_scale_mode();
        self.apply_surface_scale(mode);
        let (phys_w, phys_h, dpi_scale) =
            compute_physical_metrics(self.logical_width, self.logical_height, mode);
        let changed = self.metrics.update(phys_w, phys_h, dpi_scale);
        if let Some(ref egl_surface) = self.egl_surface
            && changed
        {
            egl_surface.resize(phys_w, phys_h, 0, 0);
        }
        if emit_event && changed {
            self.events.push(WindowEvent::Resized {
                width: phys_w,
                height: phys_h,
                dpi_scale,
            });
        }
        (phys_w, phys_h, dpi_scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_physical_metrics_handles_integer_and_fractional_scales() {
        assert_eq!(
            compute_physical_metrics(1280, 720, ScaleMode::Integer { scale: 2 }),
            (2560, 1440, 2.0)
        );
        assert_eq!(
            compute_physical_metrics(100, 50, ScaleMode::Fractional { scale_120: 180 }),
            (150, 75, 1.5)
        );
        assert_eq!(
            compute_physical_metrics(1281, 721, ScaleMode::Fractional { scale_120: 180 }),
            (1922, 1082, 1.5)
        );
        assert_eq!(
            compute_physical_metrics(0, -10, ScaleMode::Integer { scale: 0 }),
            (1, 1, 1.0)
        );
    }
}
