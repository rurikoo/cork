use std::ffi::{c_uint, c_void};

use super::HostEglFns;

pub(super) const EGL_DONT_CARE: i32 = -1;
pub(super) const EGL_CONFIG_ID: i32 = 0x3028;
pub(super) const EGL_NONE: i32 = 0x3038;
pub(super) const EGL_SURFACE_TYPE: i32 = 0x3033;
pub(super) const EGL_PBUFFER_BIT: i32 = 0x0001;
pub(super) const EGL_WINDOW_BIT: i32 = 0x0004;
pub(super) const EGL_HEIGHT: i32 = 0x3056;
pub(super) const EGL_WIDTH: i32 = 0x3057;
pub(super) const EGL_PLATFORM_WAYLAND_KHR: c_uint = 0x31D8;

pub(super) fn patch_surface_type(attrib_list: *const i32, clear_window: bool) -> Vec<i32> {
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

pub(super) fn has_exact_config_id(attrib_list: *const i32) -> bool {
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

pub(super) unsafe fn config_supports_pbuffer(
    fns: &HostEglFns,
    dpy: *mut c_void,
    cfg: *mut c_void,
) -> bool {
    let mut surf = 0i32;
    let ok = unsafe { (fns.get_config_attrib)(dpy, cfg, EGL_SURFACE_TYPE, &raw mut surf) != 0 };
    ok && (surf & EGL_PBUFFER_BIT) != 0
}
