mod asset;
mod log;
mod looper;
mod looper_poll;
#[cfg(test)]
mod looper_tests;
#[cfg(test)]
mod tests;

use std::ffi::{c_char, c_void};
use std::ptr;

use super::SymTable;
use crate::window;
use asset::{
    FakeAsset, asset_len, asset_open, asset_open_fd, asset_read, asset_rem_len, asset_seek,
};
use looper::{
    alooper_acquire, alooper_add_fd, alooper_for_thread, alooper_prepare, alooper_release,
    alooper_remove_fd, alooper_wake,
};
use looper_poll::{alooper_poll_all, alooper_poll_once};

pub use asset::set_assets_dir;
pub use log::liblog;
pub use looper::{
    ALOOPER_EVENT_INPUT, LooperCallback, add_thread_looper_fd, prepare_thread_looper,
    remove_thread_looper_fd,
};
pub use looper_poll::poll_thread_looper;

unsafe fn write_two_chars(out: *mut c_char, a: u8, b: u8) {
    if !out.is_null() {
        unsafe {
            *out = a as c_char;
            *out.add(1) = b as c_char;
            *out.add(2) = 0;
        }
    }
}

pub fn libandroid() -> SymTable {
    shims! {
        fn "AAssetManager_fromJava"(_env: *mut c_void, _obj: *mut c_void) -> *mut c_void { ptr::without_provenance_mut(0x1001) },
        "AAssetManager_open" => asset_open,
        fn "AAsset_close"(a: *mut c_void) { if !a.is_null() { drop(unsafe { Box::from_raw(a.cast::<FakeAsset>()) }); } },
        "AAsset_read" => asset_read,
        "AAsset_seek" => asset_seek,
        "AAsset_seek64" => asset_seek,
        "AAsset_getLength" => asset_len,
        "AAsset_getLength64" => asset_len,
        "AAsset_getRemainingLength" => asset_rem_len,
        "AAsset_getRemainingLength64" => asset_rem_len,
        fn "AAsset_getBuffer"(a: *mut c_void) -> *const c_void { if a.is_null() { ptr::null() } else { unsafe { &*a.cast::<FakeAsset>() }.data.as_ptr().cast() } },
        "AAsset_openFileDescriptor" => asset_open_fd,

        fn "AConfiguration_new"() -> *mut c_void { ptr::without_provenance_mut(0x1002) },
        fn "AConfiguration_getCountry"(_cfg: *mut c_void, out: *mut c_char) { unsafe { write_two_chars(out, b'U', b'S') }; },
        fn "AConfiguration_getDensity"(_cfg: *mut c_void) -> i32 { window::active_metrics().snapshot().density_dpi() },
        fn "AConfiguration_getLanguage"(_cfg: *mut c_void, out: *mut c_char) { unsafe { write_two_chars(out, b'e', b'n') }; },
        fn "AConfiguration_getNavHidden"(_cfg: *mut c_void) -> i32 { 1 },
        fn "AConfiguration_getScreenHeightDp"(_cfg: *mut c_void) -> i32 { window::active_metrics().snapshot().screen_height_dp() },
        fn "AConfiguration_getScreenWidthDp"(_cfg: *mut c_void) -> i32 { window::active_metrics().snapshot().screen_width_dp() },
        fn "AConfiguration_getScreenSize"(_cfg: *mut c_void) -> i32 { 2 },

        "ALooper_forThread" => alooper_for_thread,
        "ALooper_prepare" => alooper_prepare,
        "ALooper_acquire" => alooper_acquire,
        "ALooper_release" => alooper_release,
        "ALooper_pollOnce" => alooper_poll_once,
        "ALooper_pollAll" => alooper_poll_all,
        "ALooper_wake" => alooper_wake,
        "ALooper_addFd" => alooper_add_fd,
        "ALooper_removeFd" => alooper_remove_fd,

        fn "ANativeWindow_fromSurface"(_env: *mut c_void, _surf: *mut c_void) -> *mut c_void { window::native_window_ptr() },
        fn "ANativeWindow_acquire"(w: *mut c_void) { window::acquire_native_window(w); },
        fn "ANativeWindow_release"(w: *mut c_void) { window::release_native_window(w); },
        fn "ANativeWindow_getWidth"(w: *mut c_void) -> i32 { window::native_window_dimensions(w).0 },
        fn "ANativeWindow_getHeight"(w: *mut c_void) -> i32 { window::native_window_dimensions(w).1 },
        fn "ANativeWindow_getFormat"(_w: *mut c_void) -> i32 { 1 },

        stub neg1 => [
            "ANativeWindow_lock",
        ],
        stub zero => [
            "AConfiguration_delete", "AConfiguration_fromAssetManager",
            "ANativeWindow_setBuffersGeometry", "ANativeWindow_unlockAndPost",
            "AHardwareBuffer_acquire", "AHardwareBuffer_release",
        ],
    }
}
