use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::SymTable;
use crate::window::{self, EglWindowTarget};

const EGL_DONT_CARE: i32 = -1;
const EGL_CONFIG_ID: i32 = 0x3028;
const EGL_NONE: i32 = 0x3038;
const EGL_SURFACE_TYPE: i32 = 0x3033;
const EGL_PBUFFER_BIT: i32 = 0x0001;
const EGL_WINDOW_BIT: i32 = 0x0004;
const EGL_HEIGHT: i32 = 0x3056;
const EGL_WIDTH: i32 = 0x3057;
const EGL_PLATFORM_WAYLAND_KHR: c_uint = 0x31D8;

type EglGetDisplayFn = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type EglGetProcAddressFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type EglGetPlatformDisplayFn =
    unsafe extern "C" fn(c_uint, *mut c_void, *const isize) -> *mut c_void;
type EglGetPlatformDisplayExtFn =
    unsafe extern "C" fn(c_uint, *mut c_void, *const i32) -> *mut c_void;
type EglChooseConfigFn =
    unsafe extern "C" fn(*mut c_void, *const i32, *mut *mut c_void, i32, *mut i32) -> c_uint;
type EglGetConfigAttribFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i32, *mut i32) -> c_uint;
type EglCreateWindowSurfaceFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *const i32) -> *mut c_void;
type EglCreatePbufferSurfaceFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *const i32) -> *mut c_void;
type EglSwapBuffersFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint;

struct HostEglFns {
    get_display: EglGetDisplayFn,
    get_proc_address: EglGetProcAddressFn,
    get_platform_display: Option<EglGetPlatformDisplayFn>,
    get_platform_display_ext: Option<EglGetPlatformDisplayExtFn>,
    choose_config: EglChooseConfigFn,
    get_config_attrib: EglGetConfigAttribFn,
    create_window_surface: EglCreateWindowSurfaceFn,
    create_pbuffer_surface: EglCreatePbufferSurfaceFn,
    swap_buffers: EglSwapBuffersFn,
}

static HOST_EGL_FNS: OnceLock<HostEglFns> = OnceLock::new();
static EGL_SWAP_COUNT: AtomicU64 = AtomicU64::new(0);
static HEADLESS_SURFACE: AtomicBool = AtomicBool::new(true);

unsafe extern "C" {
    static mut stdout: *mut libc::FILE;
    fn printf(fmt: *const c_char, _: ...) -> c_int;
}

/// switch between headless pbuffer and wayland window surfaces
pub fn set_headless_surface(headless: bool) {
    HEADLESS_SURFACE.store(headless, Ordering::Release);
}

/// true when egl surfaces use headless pbuffers
pub fn is_headless_surface() -> bool {
    HEADLESS_SURFACE.load(Ordering::Acquire)
}

/// number of eglSwapBuffers calls completed by the loaded guest library
pub fn egl_swap_count() -> u64 {
    EGL_SWAP_COUNT.load(Ordering::Relaxed)
}

fn patch_surface_type(attrib_list: *const i32, clear_window: bool) -> Vec<i32> {
    let mut patched = Vec::with_capacity(32);
    let mut saw_surface_type = false;
    if !attrib_list.is_null() {
        let mut i = 0usize;
        while i < 128 {
            let key = unsafe { *attrib_list.add(i) };
            if key == EGL_NONE {
                break;
            }
            let val = unsafe { *attrib_list.add(i + 1) };
            if key == EGL_SURFACE_TYPE {
                saw_surface_type = true;
                let next = if val == EGL_DONT_CARE {
                    if clear_window {
                        EGL_PBUFFER_BIT
                    } else {
                        EGL_WINDOW_BIT | EGL_PBUFFER_BIT
                    }
                } else if clear_window {
                    (val & !EGL_WINDOW_BIT) | EGL_PBUFFER_BIT
                } else {
                    val | EGL_PBUFFER_BIT
                };
                patched.extend([key, next]);
            } else {
                patched.extend([key, val]);
            }
            i += 2;
        }
    }
    if !saw_surface_type {
        let default_bits = if clear_window {
            EGL_PBUFFER_BIT
        } else {
            EGL_WINDOW_BIT | EGL_PBUFFER_BIT
        };
        patched.extend([EGL_SURFACE_TYPE, default_bits]);
    }
    patched.push(EGL_NONE);
    patched
}

fn has_exact_config_id(attrib_list: *const i32) -> bool {
    if attrib_list.is_null() {
        return false;
    }
    let mut i = 0usize;
    while i < 128 {
        let key = unsafe { *attrib_list.add(i) };
        if key == EGL_NONE {
            break;
        }
        let val = unsafe { *attrib_list.add(i + 1) };
        if key == EGL_CONFIG_ID && val != EGL_DONT_CARE {
            return true;
        }
        i += 2;
    }
    false
}

unsafe fn config_supports_pbuffer(fns: &HostEglFns, dpy: *mut c_void, cfg: *mut c_void) -> bool {
    let mut surf = 0i32;
    let ok = unsafe { (fns.get_config_attrib)(dpy, cfg, EGL_SURFACE_TYPE, &raw mut surf) != 0 };
    ok && (surf & EGL_PBUFFER_BIT) != 0
}

unsafe extern "C" fn egl_get_display(display_id: *mut c_void) -> *mut c_void {
    let Some(fns) = HOST_EGL_FNS.get() else {
        return ptr::null_mut();
    };
    if !is_headless_surface()
        && display_id.is_null()
        && let Some(wl_display) = window::active_wl_display()
    {
        if let Some(get_platform) = fns.get_platform_display {
            let dpy = unsafe { get_platform(EGL_PLATFORM_WAYLAND_KHR, wl_display, ptr::null()) };
            if !dpy.is_null() {
                return dpy;
            }
        }
        if let Some(get_platform_ext) = fns.get_platform_display_ext {
            let dpy =
                unsafe { get_platform_ext(EGL_PLATFORM_WAYLAND_KHR, wl_display, ptr::null()) };
            if !dpy.is_null() {
                return dpy;
            }
        }
        return unsafe { (fns.get_display)(wl_display) };
    }
    unsafe { (fns.get_display)(display_id) }
}

unsafe extern "C" fn egl_get_proc_address(procname: *const c_char) -> *mut c_void {
    if procname.is_null() {
        return ptr::null_mut();
    }
    match unsafe { CStr::from_ptr(procname) }.to_bytes() {
        b"eglGetDisplay" => return egl_get_display as *mut c_void,
        b"eglGetProcAddress" => return egl_get_proc_address as *mut c_void,
        b"eglChooseConfig" => return egl_choose_config as *mut c_void,
        b"eglCreateWindowSurface" => return egl_create_window_surface as *mut c_void,
        b"eglSwapBuffers" => return egl_swap_buffers as *mut c_void,
        _ => {}
    }
    HOST_EGL_FNS.get().map_or(ptr::null_mut(), |fns| unsafe {
        (fns.get_proc_address)(procname)
    })
}

unsafe extern "C" fn egl_choose_config(
    dpy: *mut c_void,
    attrib_list: *const i32,
    configs: *mut *mut c_void,
    config_size: i32,
    num_config: *mut i32,
) -> c_uint {
    let Some(fns) = HOST_EGL_FNS.get() else {
        return 0;
    };
    if num_config.is_null() || !is_headless_surface() {
        return unsafe { (fns.choose_config)(dpy, attrib_list, configs, config_size, num_config) };
    }

    // EGL ignores EGL_SURFACE_TYPE when EGL_CONFIG_ID is set, so verify pbuffer support directly
    if has_exact_config_id(attrib_list) {
        let mut probe: *mut c_void = ptr::null_mut();
        let mut probe_count = 0i32;
        let ok = unsafe {
            (fns.choose_config)(dpy, attrib_list, &raw mut probe, 1, &raw mut probe_count)
        };
        if ok == 0 {
            return 0;
        }
        if probe_count <= 0 || !unsafe { config_supports_pbuffer(fns, dpy, probe) } {
            unsafe { *num_config = 0 };
            return ok;
        }
        return unsafe { (fns.choose_config)(dpy, attrib_list, configs, config_size, num_config) };
    }

    let mut last_ok = 0;
    for clear_window in [false, true] {
        let patched = patch_surface_type(attrib_list, clear_window);
        let ok =
            unsafe { (fns.choose_config)(dpy, patched.as_ptr(), configs, config_size, num_config) };
        last_ok = ok;
        if ok != 0 && unsafe { *num_config } > 0 {
            return ok;
        }
    }

    last_ok
}

unsafe extern "C" fn egl_create_window_surface(
    dpy: *mut c_void,
    config: *mut c_void,
    win: usize,
    attrib_list: *const i32,
) -> *mut c_void {
    let Some(fns) = HOST_EGL_FNS.get() else {
        return ptr::null_mut();
    };
    match window::resolve_egl_target(win) {
        Some(EglWindowTarget::Headless { width, height }) => {
            let pbuf = [EGL_WIDTH, width, EGL_HEIGHT, height, EGL_NONE];
            unsafe { (fns.create_pbuffer_surface)(dpy, config, pbuf.as_ptr()) }
        }
        Some(EglWindowTarget::Wayland {
            wl_egl_window,
            width,
            height,
        }) => {
            if is_headless_surface() {
                let pbuf = [EGL_WIDTH, width, EGL_HEIGHT, height, EGL_NONE];
                unsafe { (fns.create_pbuffer_surface)(dpy, config, pbuf.as_ptr()) }
            } else {
                unsafe {
                    (fns.create_window_surface)(dpy, config, wl_egl_window as usize, attrib_list)
                }
            }
        }
        None => unsafe { (fns.create_window_surface)(dpy, config, win, attrib_list) },
    }
}

unsafe extern "C" fn egl_swap_buffers(dpy: *mut c_void, surface: *mut c_void) -> c_uint {
    let Some(fns) = HOST_EGL_FNS.get() else {
        return 0;
    };
    let ok = unsafe { (fns.swap_buffers)(dpy, surface) };
    if ok != 0 && EGL_SWAP_COUNT.fetch_add(1, Ordering::Relaxed) == 0 {
        unsafe {
            printf(c"[egl] first frame presented via eglSwapBuffers\n".as_ptr());
            libc::fflush(stdout);
        }
    }
    ok
}

pub unsafe fn symbols(h_libegl: *mut c_void) -> SymTable {
    if h_libegl.is_null() {
        return Vec::new();
    }
    let get_dpy = unsafe { libc::dlsym(h_libegl, c"eglGetDisplay".as_ptr()) };
    let get_proc = unsafe { libc::dlsym(h_libegl, c"eglGetProcAddress".as_ptr()) };
    let choose = unsafe { libc::dlsym(h_libegl, c"eglChooseConfig".as_ptr()) };
    let get_attrib = unsafe { libc::dlsym(h_libegl, c"eglGetConfigAttrib".as_ptr()) };
    let create_win = unsafe { libc::dlsym(h_libegl, c"eglCreateWindowSurface".as_ptr()) };
    let create_pbuf = unsafe { libc::dlsym(h_libegl, c"eglCreatePbufferSurface".as_ptr()) };
    let swap_bufs = unsafe { libc::dlsym(h_libegl, c"eglSwapBuffers".as_ptr()) };
    if get_dpy.is_null()
        || get_proc.is_null()
        || choose.is_null()
        || get_attrib.is_null()
        || create_win.is_null()
        || create_pbuf.is_null()
        || swap_bufs.is_null()
    {
        return Vec::new();
    }
    let get_proc_address: EglGetProcAddressFn =
        unsafe { std::mem::transmute::<*mut c_void, EglGetProcAddressFn>(get_proc) };

    let mut get_plat = unsafe { libc::dlsym(h_libegl, c"eglGetPlatformDisplay".as_ptr()) };
    if get_plat.is_null() {
        get_plat = unsafe { get_proc_address(c"eglGetPlatformDisplay".as_ptr()) };
    }
    let get_plat_ext = unsafe { get_proc_address(c"eglGetPlatformDisplayEXT".as_ptr()) };

    let _ = HOST_EGL_FNS.set(HostEglFns {
        get_display: unsafe { std::mem::transmute::<*mut c_void, EglGetDisplayFn>(get_dpy) },
        get_proc_address,
        get_platform_display: (!get_plat.is_null()).then(|| unsafe {
            std::mem::transmute::<*mut c_void, EglGetPlatformDisplayFn>(get_plat)
        }),
        get_platform_display_ext: (!get_plat_ext.is_null()).then(|| unsafe {
            std::mem::transmute::<*mut c_void, EglGetPlatformDisplayExtFn>(get_plat_ext)
        }),
        choose_config: unsafe { std::mem::transmute::<*mut c_void, EglChooseConfigFn>(choose) },
        get_config_attrib: unsafe {
            std::mem::transmute::<*mut c_void, EglGetConfigAttribFn>(get_attrib)
        },
        create_window_surface: unsafe {
            std::mem::transmute::<*mut c_void, EglCreateWindowSurfaceFn>(create_win)
        },
        create_pbuffer_surface: unsafe {
            std::mem::transmute::<*mut c_void, EglCreatePbufferSurfaceFn>(create_pbuf)
        },
        swap_buffers: unsafe { std::mem::transmute::<*mut c_void, EglSwapBuffersFn>(swap_bufs) },
    });
    shims! {
        "eglGetDisplay" => egl_get_display,
        "eglGetProcAddress" => egl_get_proc_address,
        "eglChooseConfig" => egl_choose_config,
        "eglCreateWindowSurface" => egl_create_window_surface,
        "eglSwapBuffers" => egl_swap_buffers,
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;

    use super::*;

    const EGL_OPENGL_ES_API: c_uint = 0x30A0;
    const EGL_RENDERABLE_TYPE: i32 = 0x3040;
    const EGL_OPENGL_ES2_BIT: i32 = 0x0004;
    const EGL_RED_SIZE: i32 = 0x3024;
    const EGL_GREEN_SIZE: i32 = 0x3023;
    const EGL_BLUE_SIZE: i32 = 0x3022;
    const EGL_CONTEXT_CLIENT_VERSION: i32 = 0x3098;
    const GL_COLOR_BUFFER_BIT: c_uint = 0x4000;

    fn open_host_libegl() -> *mut c_void {
        for name in ["libEGL.so.1", "libEGL.so"] {
            let c_name = CString::new(name).unwrap();
            let h = unsafe { libc::dlopen(c_name.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
            if !h.is_null() {
                return h;
            }
        }
        ptr::null_mut()
    }

    #[test]
    fn patch_surface_type_adds_pbuffer_before_dropping_window() {
        let attribs = [EGL_SURFACE_TYPE, EGL_WINDOW_BIT, EGL_NONE];
        assert_eq!(
            patch_surface_type(attribs.as_ptr(), false),
            vec![EGL_SURFACE_TYPE, EGL_WINDOW_BIT | EGL_PBUFFER_BIT, EGL_NONE]
        );
        assert_eq!(
            patch_surface_type(attribs.as_ptr(), true),
            vec![EGL_SURFACE_TYPE, EGL_PBUFFER_BIT, EGL_NONE]
        );
        assert_eq!(
            patch_surface_type(ptr::null(), false),
            vec![EGL_SURFACE_TYPE, EGL_WINDOW_BIT | EGL_PBUFFER_BIT, EGL_NONE]
        );
        assert_eq!(
            patch_surface_type(ptr::null(), true),
            vec![EGL_SURFACE_TYPE, EGL_PBUFFER_BIT, EGL_NONE]
        );
        let dont_care = [EGL_SURFACE_TYPE, EGL_DONT_CARE, EGL_NONE];
        assert_eq!(
            patch_surface_type(dont_care.as_ptr(), false),
            vec![EGL_SURFACE_TYPE, EGL_WINDOW_BIT | EGL_PBUFFER_BIT, EGL_NONE]
        );
        assert_eq!(
            patch_surface_type(dont_care.as_ptr(), true),
            vec![EGL_SURFACE_TYPE, EGL_PBUFFER_BIT, EGL_NONE]
        );
    }

    #[test]
    fn egl_get_proc_address_intercepts_shimmed_symbols_and_forwards_others() {
        let _guard = window::test_lock();
        assert_eq!(
            unsafe { egl_get_proc_address(c"eglGetDisplay".as_ptr()) },
            egl_get_display as *mut c_void
        );
        assert_eq!(
            unsafe { egl_get_proc_address(c"eglGetProcAddress".as_ptr()) },
            egl_get_proc_address as *mut c_void
        );
        assert_eq!(
            unsafe { egl_get_proc_address(c"eglChooseConfig".as_ptr()) },
            egl_choose_config as *mut c_void
        );
        assert_eq!(
            unsafe { egl_get_proc_address(c"eglCreateWindowSurface".as_ptr()) },
            egl_create_window_surface as *mut c_void
        );
        assert_eq!(
            unsafe { egl_get_proc_address(c"eglSwapBuffers".as_ptr()) },
            egl_swap_buffers as *mut c_void
        );
        assert!(unsafe { egl_get_proc_address(ptr::null()) }.is_null());

        let h_libegl = open_host_libegl();
        if h_libegl.is_null() {
            return;
        }
        let syms = unsafe { symbols(h_libegl) };
        assert_eq!(syms.len(), 5);

        let host_init = unsafe { egl_get_proc_address(c"eglInitialize".as_ptr()) };
        assert!(!host_init.is_null());
    }

    #[test]
    fn headless_toggle_switches_mode() {
        let _guard = window::test_lock();
        let prev = is_headless_surface();
        set_headless_surface(false);
        assert!(!is_headless_surface());
        set_headless_surface(true);
        assert!(is_headless_surface());
        set_headless_surface(prev);
    }

    #[test]
    fn wayland_window_egl_rendering_and_resize_integration() {
        let _guard = window::test_lock();
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return;
        }

        let mut wl_win =
            window::WaylandWindow::open(320, 240, "cork-wayland-test").expect("open WaylandWindow");
        wl_win.activate();
        set_headless_surface(false);

        let native_win = window::native_window_ptr();
        assert!(!native_win.is_null());
        assert!(window::active_wl_display().is_some());
        let initial_snap = wl_win.metrics().snapshot();
        assert_eq!(
            window::native_window_dimensions(native_win),
            (initial_snap.width, initial_snap.height)
        );
        assert!(matches!(
            window::resolve_egl_target(native_win as usize),
            Some(EglWindowTarget::Wayland { width, height, .. })
                if width == initial_snap.width && height == initial_snap.height
        ));

        let h_libegl = open_host_libegl();
        if h_libegl.is_null() {
            let (new_w, new_h, _) = wl_win.apply_test_resize(640, 480);
            assert_eq!(window::native_window_dimensions(native_win), (new_w, new_h));
            let events = wl_win.dispatch_pending().unwrap();
            assert!(events.iter().any(|ev| matches!(
                ev,
                window::WindowEvent::Resized { width, height, .. }
                    if *width == new_w && *height == new_h
            )));
            window::release_native_window(native_win);
            set_headless_surface(true);
            drop(wl_win);
            assert!(window::active_wl_display().is_none());
            return;
        }

        let syms = unsafe { symbols(h_libegl) };
        assert_eq!(syms.len(), 5);

        let egl_initialize: unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32) -> c_uint =
            unsafe { std::mem::transmute(libc::dlsym(h_libegl, c"eglInitialize".as_ptr())) };
        let egl_bind_api: unsafe extern "C" fn(c_uint) -> c_uint =
            unsafe { std::mem::transmute(libc::dlsym(h_libegl, c"eglBindAPI".as_ptr())) };
        let egl_create_context: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *const i32,
        ) -> *mut c_void =
            unsafe { std::mem::transmute(libc::dlsym(h_libegl, c"eglCreateContext".as_ptr())) };
        let egl_make_current: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *mut c_void,
        ) -> c_uint =
            unsafe { std::mem::transmute(libc::dlsym(h_libegl, c"eglMakeCurrent".as_ptr())) };
        let egl_query_surface: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            i32,
            *mut i32,
        ) -> c_uint =
            unsafe { std::mem::transmute(libc::dlsym(h_libegl, c"eglQuerySurface".as_ptr())) };
        let egl_destroy_surface: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint =
            unsafe { std::mem::transmute(libc::dlsym(h_libegl, c"eglDestroySurface".as_ptr())) };
        let egl_destroy_context: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint =
            unsafe { std::mem::transmute(libc::dlsym(h_libegl, c"eglDestroyContext".as_ptr())) };
        let egl_terminate: unsafe extern "C" fn(*mut c_void) -> c_uint =
            unsafe { std::mem::transmute(libc::dlsym(h_libegl, c"eglTerminate".as_ptr())) };

        let dpy = unsafe { egl_get_display(ptr::null_mut()) };
        assert!(
            !dpy.is_null(),
            "eglGetDisplay(EGL_DEFAULT_DISPLAY) returned null"
        );

        let mut major = 0;
        let mut minor = 0;
        assert_ne!(
            unsafe { egl_initialize(dpy, &raw mut major, &raw mut minor) },
            0
        );
        assert_ne!(unsafe { egl_bind_api(EGL_OPENGL_ES_API) }, 0);

        let cfg_attribs = [
            EGL_SURFACE_TYPE,
            EGL_WINDOW_BIT,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES2_BIT,
            EGL_RED_SIZE,
            8,
            EGL_GREEN_SIZE,
            8,
            EGL_BLUE_SIZE,
            8,
            EGL_NONE,
        ];
        let mut config: *mut c_void = ptr::null_mut();
        let mut num_cfg = 0i32;
        assert_ne!(
            unsafe {
                egl_choose_config(
                    dpy,
                    cfg_attribs.as_ptr(),
                    &raw mut config,
                    1,
                    &raw mut num_cfg,
                )
            },
            0
        );
        assert!(num_cfg > 0 && !config.is_null());

        let surface =
            unsafe { egl_create_window_surface(dpy, config, native_win as usize, ptr::null()) };
        assert!(!surface.is_null(), "eglCreateWindowSurface returned null");

        let ctx_attribs = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
        let ctx = unsafe { egl_create_context(dpy, config, ptr::null_mut(), ctx_attribs.as_ptr()) };
        assert!(!ctx.is_null(), "eglCreateContext returned null");
        assert_ne!(unsafe { egl_make_current(dpy, surface, surface, ctx) }, 0);

        let gl_clear_ptr = unsafe { egl_get_proc_address(c"glClear".as_ptr()) };
        assert!(
            !gl_clear_ptr.is_null(),
            "glClear unavailable via eglGetProcAddress"
        );
        let gl_clear: unsafe extern "C" fn(c_uint) = unsafe { std::mem::transmute(gl_clear_ptr) };

        let swaps_before = egl_swap_count();
        unsafe { gl_clear(GL_COLOR_BUFFER_BIT) };
        assert_ne!(unsafe { egl_swap_buffers(dpy, surface) }, 0);
        assert!(egl_swap_count() > swaps_before);
        assert_eq!(
            wl_win.attached_egl_size(),
            (initial_snap.width, initial_snap.height)
        );

        wl_win.roundtrip().unwrap();
        let _ = wl_win.dispatch_pending().unwrap();

        let (new_w, new_h, _) = wl_win.apply_test_resize(640, 480);
        assert_eq!(window::native_window_dimensions(native_win), (new_w, new_h));
        let events = wl_win.dispatch_pending().unwrap();
        assert!(events.iter().any(|ev| matches!(
            ev,
            window::WindowEvent::Resized { width, height, .. }
                if *width == new_w && *height == new_h
        )));

        let mut attached = wl_win.attached_egl_size();
        for _ in 0..3 {
            unsafe { gl_clear(GL_COLOR_BUFFER_BIT) };
            assert_ne!(unsafe { egl_swap_buffers(dpy, surface) }, 0);
            attached = wl_win.attached_egl_size();
            if attached == (new_w, new_h) {
                break;
            }
        }
        assert_eq!(attached, (new_w, new_h));

        let mut surf_w = 0;
        let mut surf_h = 0;
        assert_ne!(
            unsafe { egl_query_surface(dpy, surface, EGL_WIDTH, &raw mut surf_w) },
            0
        );
        assert_ne!(
            unsafe { egl_query_surface(dpy, surface, EGL_HEIGHT, &raw mut surf_h) },
            0
        );
        assert_eq!((surf_w, surf_h), (new_w, new_h));

        unsafe {
            egl_make_current(dpy, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            egl_destroy_surface(dpy, surface);
            egl_destroy_context(dpy, ctx);
            egl_terminate(dpy);
        }
        window::release_native_window(native_win);
        set_headless_surface(true);
        drop(wl_win);
        assert!(window::active_wl_display().is_none());
    }
}
