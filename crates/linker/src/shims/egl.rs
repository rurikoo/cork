use std::ffi::{c_char, c_int, c_uint, c_void};
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::SymTable;
use super::android::{FAKE_NATIVE_WINDOW_ADDR, FAKE_WINDOW_HEIGHT, FAKE_WINDOW_WIDTH};

const EGL_DONT_CARE: i32 = -1;
const EGL_CONFIG_ID: i32 = 0x3028;
const EGL_NONE: i32 = 0x3038;
const EGL_SURFACE_TYPE: i32 = 0x3033;
const EGL_PBUFFER_BIT: i32 = 0x0001;
const EGL_WINDOW_BIT: i32 = 0x0004;
const EGL_HEIGHT: i32 = 0x3056;
const EGL_WIDTH: i32 = 0x3057;

type EglChooseConfigFn =
    unsafe extern "C" fn(*mut c_void, *const i32, *mut *mut c_void, i32, *mut i32) -> c_uint;
type EglGetConfigAttribFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i32, *mut i32) -> c_uint;
type EglCreateWindowSurfaceFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *const i32) -> *mut c_void;
type EglCreatePbufferSurfaceFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *const i32) -> *mut c_void;
type EglSwapBuffersFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_uint;

struct HostEglFns {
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
    if num_config.is_null() || !HEADLESS_SURFACE.load(Ordering::Relaxed) {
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

    // fake ANativeWindow uses a pbuffer, so prefer pbuffer-capable configs first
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
    // TODO: FOR NOW!!
    // for now, fake ANativeWindow uses a headless EGL pbuffer
    if win == FAKE_NATIVE_WINDOW_ADDR {
        let pbuf = [
            EGL_WIDTH,
            FAKE_WINDOW_WIDTH,
            EGL_HEIGHT,
            FAKE_WINDOW_HEIGHT,
            EGL_NONE,
        ];
        return unsafe { (fns.create_pbuffer_surface)(dpy, config, pbuf.as_ptr()) };
    }
    unsafe { (fns.create_window_surface)(dpy, config, win, attrib_list) }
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
    let choose = unsafe { libc::dlsym(h_libegl, c"eglChooseConfig".as_ptr()) };
    let get_attrib = unsafe { libc::dlsym(h_libegl, c"eglGetConfigAttrib".as_ptr()) };
    let create_win = unsafe { libc::dlsym(h_libegl, c"eglCreateWindowSurface".as_ptr()) };
    let create_pbuf = unsafe { libc::dlsym(h_libegl, c"eglCreatePbufferSurface".as_ptr()) };
    let swap_bufs = unsafe { libc::dlsym(h_libegl, c"eglSwapBuffers".as_ptr()) };
    if choose.is_null()
        || get_attrib.is_null()
        || create_win.is_null()
        || create_pbuf.is_null()
        || swap_bufs.is_null()
    {
        return Vec::new();
    }
    let _ = HOST_EGL_FNS.set(HostEglFns {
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
        "eglChooseConfig" => egl_choose_config,
        "eglCreateWindowSurface" => egl_create_window_surface,
        "eglSwapBuffers" => egl_swap_buffers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
