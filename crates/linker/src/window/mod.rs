mod cursor;
mod dispatch;
mod events;
mod input;
mod input_dispatch;
mod native;
mod pointer;
mod repeat;
mod state;
#[cfg(test)]
mod tests;
mod xkb;
mod xkb_compose;
mod xkb_fallback;

use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jni::WindowMetrics;
use wayland_client::backend::{ReadEventsGuard, WaylandError};
use wayland_client::{Connection, EventQueue, Proxy};
use wayland_egl::WlEglSurface;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1;

pub use events::{KeyModifiers, MouseButton, WindowEvent};

#[cfg(test)]
pub(crate) use native::test_lock;
pub use native::{
    EglWindowTarget, NativeWindow, NativeWindowBackend, WaylandNativeHandles,
    acquire_native_window, active_metrics, active_wl_display, native_window_dimensions,
    native_window_ptr, register_headless_window, release_native_window, resolve_egl_target,
};
use native::{deactivate_native_window, set_active_window};
use state::{APP_ID, ConfigureState, WaylandState};

/// wayland toplevel window using `xdg_toplevel` and `wl_egl_window`
pub struct WaylandWindow {
    active_native: Option<Arc<NativeWindow>>,
    // libwayland requires proxies and event queue to drop before connection
    state: WaylandState,
    event_queue: EventQueue<WaylandState>,
    conn: Connection,
}

impl Drop for WaylandWindow {
    fn drop(&mut self) {
        if let Some(native) = self.active_native.take() {
            deactivate_native_window(&native);
        }
        // wayland-egl requires destroying wl_egl_window before wl_surface
        self.state.egl_surface = None;
        self.state.input.destroy();
        if let Some(deco) = self.state.decoration.take() {
            deco.destroy();
        }
        if let Some(fs) = self.state.fractional_scale.take() {
            fs.destroy();
        }
        if let Some(vp) = self.state.viewport.take() {
            vp.destroy();
        }
        if let Some(toplevel) = self.state.xdg_toplevel.take() {
            toplevel.destroy();
        }
        if let Some(xdg_surface) = self.state.xdg_surface.take() {
            xdg_surface.destroy();
        }
        if let Some(surface) = self.state.wl_surface.take() {
            surface.destroy();
        }
        let _ = self.conn.flush();
    }
}

impl WaylandWindow {
    pub fn open(initial_width: i32, initial_height: i32, title: &str) -> Result<Self, String> {
        if !wayland_egl::is_available() {
            return Err("libwayland-egl is not available".to_string());
        }
        let conn = Connection::connect_to_env()
            .map_err(|e| format!("failed to connect to Wayland compositor: {e}"))?;
        let mut event_queue = conn.new_event_queue::<WaylandState>();
        let qh = event_queue.handle();

        let display = conn.display();
        let _registry = display.get_registry(&qh, ());

        let mut state = WaylandState::new(initial_width, initial_height);
        event_queue
            .roundtrip(&mut state)
            .map_err(|e| format!("Wayland global discovery roundtrip failed: {e}"))?;

        let compositor = state
            .compositor
            .clone()
            .ok_or_else(|| "Wayland compositor missing wl_compositor global".to_string())?;
        let wm_base = state
            .wm_base
            .clone()
            .ok_or_else(|| "Wayland compositor missing xdg_wm_base global".to_string())?;

        let wl_surface = compositor.create_surface(&qh, ());
        let xdg_surface = wm_base.get_xdg_surface(&wl_surface, &qh, ());
        let xdg_toplevel = xdg_surface.get_toplevel(&qh, ());
        xdg_toplevel.set_title(title.to_string());
        xdg_toplevel.set_app_id(APP_ID.to_string());

        if let Some(ref deco_mgr) = state.decoration_manager {
            let deco = deco_mgr.get_toplevel_decoration(&xdg_toplevel, &qh, ());
            deco.set_mode(zxdg_toplevel_decoration_v1::Mode::ServerSide);
            state.decoration = Some(deco);
        }

        if let (Some(viewporter), Some(fs_mgr)) = (
            state.viewporter.clone(),
            state.fractional_scale_manager.clone(),
        ) {
            state.viewport = Some(viewporter.get_viewport(&wl_surface, &qh, ()));
            state.fractional_scale = Some(fs_mgr.get_fractional_scale(&wl_surface, &qh, ()));
        }

        wl_surface.commit();
        state.wl_surface = Some(wl_surface);
        state.xdg_surface = Some(xdg_surface);
        state.xdg_toplevel = Some(xdg_toplevel);

        event_queue
            .roundtrip(&mut state)
            .map_err(|e| format!("Wayland initial configure roundtrip failed: {e}"))?;

        for _ in 0..64 {
            if state.is_configured() {
                break;
            }
            event_queue.blocking_dispatch(&mut state).map_err(|e| {
                format!("Wayland dispatch waiting for initial configure failed: {e}")
            })?;
        }
        if !state.is_configured() {
            return Err(
                "Wayland compositor did not send initial xdg_surface.configure".to_string(),
            );
        }

        let (phys_w, phys_h, _) = state.apply_geometry(false);
        let surface_id = state
            .wl_surface
            .as_ref()
            .expect("wl_surface initialized")
            .id();
        let egl_surface = WlEglSurface::new(surface_id, phys_w, phys_h)
            .map_err(|e| format!("failed to create wl_egl_window ({phys_w}x{phys_h}): {e}"))?;
        state.egl_surface = Some(egl_surface);
        state.events.clear();

        let _ = conn.flush();

        Ok(Self {
            active_native: None,
            state,
            event_queue,
            conn,
        })
    }

    pub fn fd(&self) -> RawFd {
        self.conn.backend().poll_fd().as_raw_fd()
    }

    pub fn metrics(&self) -> Arc<WindowMetrics> {
        Arc::clone(&self.state.metrics)
    }

    pub fn flush(&self) -> Result<(), String> {
        match self.conn.flush() {
            Ok(()) => Ok(()),
            Err(WaylandError::Io(err)) if err.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(err) => Err(format!("Wayland flush failed: {err}")),
        }
    }

    pub fn dispatch_pending(&mut self) -> Result<Vec<WindowEvent>, String> {
        self.event_queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| format!("Wayland dispatch_pending failed: {e}"))?;
        Ok(std::mem::take(&mut self.state.events))
    }

    pub fn prepare_read(&mut self) -> Option<ReadEventsGuard> {
        self.event_queue.prepare_read()
    }

    pub fn read_events(guard: ReadEventsGuard) -> Result<(), String> {
        match guard.read() {
            Ok(_) => Ok(()),
            Err(WaylandError::Io(err)) if err.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(err) => Err(format!("Wayland read failed: {err}")),
        }
    }

    pub fn is_focused(&self) -> bool {
        matches!(
            self.state.configure_state,
            ConfigureState::Configured { focused: true }
        )
    }

    pub fn is_pointer_locked(&self) -> bool {
        self.state.input.pointer_locked
    }

    pub fn set_pointer_locked(&mut self, locked: bool) -> bool {
        let qh = self.event_queue.handle();
        let locked_now = self.state.input.set_pointer_locked(
            locked,
            self.state.wl_surface.as_ref(),
            self.state.compositor.as_ref(),
            self.state.shm.as_ref(),
            &qh,
        );
        let _ = self.conn.flush();
        locked_now
    }

    pub fn set_text_input_active(&mut self, session: Option<u64>) {
        let qh = self.event_queue.handle();
        self.state.input.set_text_input_active(session, &qh);
        let _ = self.conn.flush();
    }

    pub fn next_repeat_timeout(&self, now: Instant) -> Option<Duration> {
        self.state.input.repeat.next_timeout(now)
    }

    pub fn tick_repeat(&mut self, now: Instant) -> Vec<WindowEvent> {
        self.state.input.tick_repeat(now)
    }

    pub fn activate(&mut self) {
        if self.active_native.is_some() {
            return;
        }
        let handles = WaylandNativeHandles {
            wl_display: self.conn.backend().display_ptr().cast(),
            wl_surface: self
                .state
                .wl_surface
                .as_ref()
                .expect("wl_surface alive")
                .id()
                .as_ptr()
                .cast(),
            xdg_toplevel: self
                .state
                .xdg_toplevel
                .as_ref()
                .expect("xdg_toplevel alive")
                .id()
                .as_ptr()
                .cast(),
            wl_egl_window: self
                .state
                .egl_surface
                .as_ref()
                .expect("wl_egl_window alive")
                .ptr()
                .cast_mut(),
        };
        let window = NativeWindow::wayland(Arc::clone(&self.state.metrics), handles);
        set_active_window(Arc::clone(&window));
        self.active_native = Some(window);
    }

    #[cfg(test)]
    pub(crate) fn roundtrip(&mut self) -> Result<(), String> {
        self.event_queue
            .roundtrip(&mut self.state)
            .map(|_| ())
            .map_err(|e| format!("Wayland roundtrip failed: {e}"))
    }

    #[cfg(test)]
    pub(crate) fn apply_test_resize(&mut self, logical_w: i32, logical_h: i32) -> (i32, i32, f32) {
        self.state.logical_width = logical_w.max(1);
        self.state.logical_height = logical_h.max(1);
        self.state.apply_geometry(true)
    }

    #[cfg(test)]
    pub(crate) fn attached_egl_size(&self) -> (i32, i32) {
        self.state
            .egl_surface
            .as_ref()
            .map_or((0, 0), WlEglSurface::get_size)
    }
}
