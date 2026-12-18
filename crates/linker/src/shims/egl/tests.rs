use std::ffi::CString;

use super::config::{
    EGL_DONT_CARE, EGL_HEIGHT, EGL_NONE, EGL_PBUFFER_BIT, EGL_SURFACE_TYPE, EGL_WIDTH,
    EGL_WINDOW_BIT, patch_surface_type,
};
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
    ) -> c_uint = unsafe { std::mem::transmute(libc::dlsym(h_libegl, c"eglMakeCurrent".as_ptr())) };
    let egl_query_surface: unsafe extern "C" fn(*mut c_void, *mut c_void, i32, *mut i32) -> c_uint =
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
