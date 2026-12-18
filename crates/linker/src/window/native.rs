use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use jni::WindowMetrics;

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

pub(super) fn set_active_window(window: Arc<NativeWindow>) {
    let mut state = active_window_lock()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    state.replace_active(window);
}

/// register a headless `NativeWindow` with `metrics`
pub fn register_headless_window(metrics: Arc<WindowMetrics>) -> Arc<NativeWindow> {
    let window = NativeWindow::headless(metrics);
    set_active_window(Arc::clone(&window));
    window
}

pub(super) fn deactivate_native_window(window: &Arc<NativeWindow>) {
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
