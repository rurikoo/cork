use std::collections::HashMap;
use std::ffi::c_void;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use jni::WindowMetrics;
use wayland_client::backend::{ObjectId, ReadEventsGuard, WaylandError};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::{self, WlSurface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_egl::WlEglSurface;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_decoration_manager_v1::ZxdgDecorationManagerV1;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::{
    self, ZxdgToplevelDecorationV1,
};
use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::client::xdg_toplevel::{self, XdgToplevel};
use wayland_protocols::xdg::shell::client::xdg_wm_base::{self, XdgWmBase};

const APP_ID: &str = "owo.cork.shell";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowEvent {
    Resized {
        width: i32,
        height: i32,
        dpi_scale: f32,
    },
    FocusChanged(bool),
    CloseRequested,
}

#[derive(Debug, Clone, Copy)]
pub struct WaylandNativeHandles {
    pub wl_display: *mut c_void,
    pub wl_surface: *mut c_void,
    pub xdg_toplevel: *mut c_void,
    pub wl_egl_window: *mut c_void,
}

unsafe impl Send for WaylandNativeHandles {}
unsafe impl Sync for WaylandNativeHandles {}

#[derive(Debug, Clone, Copy)]
pub enum NativeWindowBackend {
    Headless,
    Wayland(WaylandNativeHandles),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EglWindowTarget {
    Headless {
        width: i32,
        height: i32,
    },
    Wayland {
        wl_egl_window: *mut c_void,
        width: i32,
        height: i32,
    },
}

/// `ANativeWindow` handle returned by `ANativeWindow_fromSurface`
pub struct NativeWindow {
    metrics: Arc<WindowMetrics>,
    backend: RwLock<NativeWindowBackend>,
    guest_refs: AtomicUsize,
}

impl NativeWindow {
    pub fn headless(metrics: Arc<WindowMetrics>) -> Arc<Self> {
        Arc::new(Self {
            metrics,
            backend: RwLock::new(NativeWindowBackend::Headless),
            guest_refs: AtomicUsize::new(0),
        })
    }

    pub fn wayland(metrics: Arc<WindowMetrics>, handles: WaylandNativeHandles) -> Arc<Self> {
        Arc::new(Self {
            metrics,
            backend: RwLock::new(NativeWindowBackend::Wayland(handles)),
            guest_refs: AtomicUsize::new(0),
        })
    }

    pub fn metrics(&self) -> &Arc<WindowMetrics> {
        &self.metrics
    }

    fn backend_snapshot(&self) -> NativeWindowBackend {
        *self.backend.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn detach_wayland(&self) {
        *self.backend.write().unwrap_or_else(PoisonError::into_inner) =
            NativeWindowBackend::Headless;
    }
}

struct ActiveWindowState {
    active: Arc<NativeWindow>,
    known: HashMap<usize, Arc<NativeWindow>>,
}

impl ActiveWindowState {
    fn new() -> Self {
        let active = NativeWindow::headless(Arc::new(WindowMetrics::headless_default()));
        let key = Arc::as_ptr(&active) as usize;
        let mut known = HashMap::new();
        known.insert(key, Arc::clone(&active));
        Self { active, known }
    }

    fn replace_active(&mut self, next: Arc<NativeWindow>) {
        let prev = std::mem::replace(&mut self.active, Arc::clone(&next));
        let next_key = Arc::as_ptr(&next) as usize;
        self.known.insert(next_key, next);
        let prev_key = Arc::as_ptr(&prev) as usize;
        if prev_key != next_key && prev.guest_refs.load(Ordering::Acquire) == 0 {
            self.known.remove(&prev_key);
        }
    }
}

static ACTIVE_WINDOW: OnceLock<RwLock<ActiveWindowState>> = OnceLock::new();

fn active_window_lock() -> &'static RwLock<ActiveWindowState> {
    ACTIVE_WINDOW.get_or_init(|| RwLock::new(ActiveWindowState::new()))
}

/// register a headless `NativeWindow` with `metrics`
pub fn register_headless_window(metrics: Arc<WindowMetrics>) -> Arc<NativeWindow> {
    let window = NativeWindow::headless(metrics);
    let mut state = active_window_lock()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    state.replace_active(Arc::clone(&window));
    window
}

fn deactivate_native_window(window: &Arc<NativeWindow>) {
    window.detach_wayland();
    let mut state = active_window_lock()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if Arc::ptr_eq(&state.active, window) {
        let fallback = NativeWindow::headless(Arc::new(WindowMetrics::headless_default()));
        state.replace_active(fallback);
    } else if window.guest_refs.load(Ordering::Acquire) == 0 {
        state.known.remove(&(Arc::as_ptr(window) as usize));
    }
}

/// acquire the active `ANativeWindow*` for `ANativeWindow_fromSurface`
pub fn native_window_ptr() -> *mut c_void {
    let state = active_window_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    state.active.guest_refs.fetch_add(1, Ordering::AcqRel);
    Arc::as_ptr(&state.active).cast_mut().cast()
}

pub fn acquire_native_window(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    let state = active_window_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(window) = state.known.get(&(ptr as usize)) {
        window.guest_refs.fetch_add(1, Ordering::AcqRel);
    }
}

pub fn release_native_window(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    let key = ptr as usize;
    let mut state = active_window_lock()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    let should_remove = if let Some(window) = state.known.get(&key) {
        let mut cur = window.guest_refs.load(Ordering::Acquire);
        loop {
            if cur == 0 {
                break false;
            }
            match window.guest_refs.compare_exchange_weak(
                cur,
                cur - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break cur == 1 && !Arc::ptr_eq(&state.active, window),
                Err(actual) => cur = actual,
            }
        }
    } else {
        false
    };
    if should_remove {
        state.known.remove(&key);
    }
}

pub fn native_window_dimensions(ptr: *mut c_void) -> (i32, i32) {
    if ptr.is_null() {
        return (0, 0);
    }
    let state = active_window_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    let window = state.known.get(&(ptr as usize)).unwrap_or(&state.active);
    let snap = window.metrics.snapshot();
    (snap.width, snap.height)
}

pub fn active_metrics() -> Arc<WindowMetrics> {
    let state = active_window_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    Arc::clone(&state.active.metrics)
}

pub fn active_wl_display() -> Option<*mut c_void> {
    let state = active_window_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    match state.active.backend_snapshot() {
        NativeWindowBackend::Wayland(handles) => Some(handles.wl_display),
        NativeWindowBackend::Headless => None,
    }
}

pub fn resolve_egl_target(win: usize) -> Option<EglWindowTarget> {
    let state = active_window_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    let window = state.known.get(&win)?;
    let snap = window.metrics.snapshot();
    Some(match window.backend_snapshot() {
        NativeWindowBackend::Headless => EglWindowTarget::Headless {
            width: snap.width,
            height: snap.height,
        },
        NativeWindowBackend::Wayland(handles) => EglWindowTarget::Wayland {
            wl_egl_window: handles.wl_egl_window,
            width: snap.width,
            height: snap.height,
        },
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScaleMode {
    Fractional { scale_120: u32 },
    Integer { scale: i32 },
}

fn compute_physical_metrics(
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
enum ConfigureState {
    PendingInitial,
    Configured { focused: bool },
}

struct OutputEntry {
    output: WlOutput,
    scale: i32,
}

struct WaylandState {
    egl_surface: Option<WlEglSurface>,
    decoration: Option<ZxdgToplevelDecorationV1>,
    fractional_scale: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    xdg_toplevel: Option<XdgToplevel>,
    xdg_surface: Option<XdgSurface>,
    wl_surface: Option<WlSurface>,

    fractional_scale_manager: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    decoration_manager: Option<ZxdgDecorationManagerV1>,
    wm_base: Option<XdgWmBase>,
    compositor: Option<WlCompositor>,
    outputs: HashMap<u32, OutputEntry>,
    entered_outputs: Vec<ObjectId>,

    logical_width: i32,
    logical_height: i32,
    pending_logical_width: i32,
    pending_logical_height: i32,
    preferred_fractional_scale_120: Option<u32>,
    preferred_buffer_scale: Option<i32>,
    viewport_destination_active: bool,

    configure_state: ConfigureState,
    pending_activated: bool,

    metrics: Arc<WindowMetrics>,
    events: Vec<WindowEvent>,
}

impl WaylandState {
    fn new(initial_width: i32, initial_height: i32) -> Self {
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
        }
    }

    fn is_configured(&self) -> bool {
        matches!(self.configure_state, ConfigureState::Configured { .. })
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

    fn apply_geometry(&mut self, emit_event: bool) -> (i32, i32, f32) {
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

delegate_noop!(WaylandState: ignore WlCompositor);
delegate_noop!(WaylandState: ignore ZxdgDecorationManagerV1);
delegate_noop!(WaylandState: ignore WpViewporter);
delegate_noop!(WaylandState: ignore WpViewport);
delegate_noop!(WaylandState: ignore WpFractionalScaleManagerV1);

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
                    state.compositor =
                        Some(registry.bind::<WlCompositor, _, _>(name, version.min(6), qh, ()));
                }
                "xdg_wm_base" if state.wm_base.is_none() => {
                    state.wm_base =
                        Some(registry.bind::<XdgWmBase, _, _>(name, version.min(6), qh, ()));
                }
                "wl_output" => {
                    let output = registry.bind::<WlOutput, _, _>(name, version.min(4), qh, name);
                    state.outputs.insert(name, OutputEntry { output, scale: 1 });
                }
                "zxdg_decoration_manager_v1" if state.decoration_manager.is_none() => {
                    state.decoration_manager =
                        Some(registry.bind::<ZxdgDecorationManagerV1, _, _>(
                            name,
                            version.min(1),
                            qh,
                            (),
                        ));
                }
                "wp_viewporter" if state.viewporter.is_none() => {
                    state.viewporter =
                        Some(registry.bind::<WpViewporter, _, _>(name, version.min(1), qh, ()));
                }
                "wp_fractional_scale_manager_v1" if state.fractional_scale_manager.is_none() => {
                    state.fractional_scale_manager =
                        Some(registry.bind::<WpFractionalScaleManagerV1, _, _>(
                            name,
                            version.min(1),
                            qh,
                            (),
                        ));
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
        _surface: &WlSurface,
        event: wl_surface::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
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

impl Dispatch<ZxdgToplevelDecorationV1, ()> for WaylandState {
    fn event(
        _state: &mut Self,
        _deco: &ZxdgToplevelDecorationV1,
        _event: zxdg_toplevel_decoration_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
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
        let mut state = active_window_lock()
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        state.replace_active(Arc::clone(&window));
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

#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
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

    #[test]
    fn headless_native_window_tracks_live_metrics_and_refcounts() {
        let _guard = test_lock();
        let metrics = Arc::new(WindowMetrics::new(1024, 768, 2.0));
        let _nw = register_headless_window(Arc::clone(&metrics));

        let ptr = native_window_ptr();
        assert!(!ptr.is_null());
        assert_ne!(ptr as usize, 0x1003);
        assert_eq!(native_window_dimensions(ptr), (1024, 768));
        assert_eq!(
            resolve_egl_target(ptr as usize),
            Some(EglWindowTarget::Headless {
                width: 1024,
                height: 768
            })
        );

        assert!(metrics.update(800, 600, 1.0));
        assert_eq!(native_window_dimensions(ptr), (800, 600));
        assert_eq!(
            resolve_egl_target(ptr as usize),
            Some(EglWindowTarget::Headless {
                width: 800,
                height: 600
            })
        );

        acquire_native_window(ptr);
        release_native_window(ptr);
        release_native_window(ptr);
        release_native_window(ptr);
    }
}
