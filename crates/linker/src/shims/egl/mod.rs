mod config;
#[cfg(test)]
mod tests;

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::SymTable;
use crate::window::{self, EglWindowTarget};
use config::{
    EGL_HEIGHT, EGL_NONE, EGL_PLATFORM_WAYLAND_KHR, EGL_WIDTH, config_supports_pbuffer,
    has_exact_config_id, patch_surface_type,
};

type EglGetDisplayFn = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type EglGetProcAddressFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type EglGetPlatformDisplayFn =
    unsafe extern "C" fn(c_uint, *mut c_void, *const isize) -> *mut c_void;
type EglGetPlatformDisplayExtFn =
    unsafe extern "C" fn(c_uint, *mut c_void, *const i32) -> *mut c_void;
type EglChooseConfigFn =
    unsafe extern "C" fn(*mut c_void, *const i32, *mut *mut c_void, i32, *mut i32) -> c_uint;
pub(super) type EglGetConfigAttribFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, i32, *mut i32) -> c_uint;
type EglCreateWindowSurfaceFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *const i32) -> *mut c_void;
type EglCreatePbufferSurfaceFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *const i32) -> *mut c_void;
type EglSwapBuffersFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint;

pub(super) struct HostEglFns {
    get_display: EglGetDisplayFn,
    get_proc_address: EglGetProcAddressFn,
    get_platform_display: Option<EglGetPlatformDisplayFn>,
    get_platform_display_ext: Option<EglGetPlatformDisplayExtFn>,
    choose_config: EglChooseConfigFn,
    pub(super) get_config_attrib: EglGetConfigAttribFn,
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

/// number of `eglSwapBuffers` calls completed by the loaded guest library
pub fn egl_swap_count() -> u64 {
    EGL_SWAP_COUNT.load(Ordering::Relaxed)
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

    // egl ignores `EGL_SURFACE_TYPE` when `EGL_CONFIG_ID` is set, so verify pbuffer support directly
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
