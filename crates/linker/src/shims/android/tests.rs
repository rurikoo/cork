use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::FromRawFd;
use std::ptr;
use std::sync::Arc;

use super::asset::{FakeAsset, asset_len, asset_open, asset_open_fd};
use super::{libandroid, set_assets_dir};
use crate::window;

#[test]
fn asset_open_fd_matches_opened_snapshot() {
    let dir = std::env::temp_dir().join(format!("cork_asset_test_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file_path = dir.join("sample.txt");
    fs::write(&file_path, b"one").unwrap();
    set_assets_dir(dir.clone());

    let asset = unsafe { asset_open(ptr::null_mut(), c"sample.txt".as_ptr(), 0) };
    assert!(!asset.is_null());
    // overwrite file on disk after opening the asset
    fs::write(&file_path, b"replaced-bytes").unwrap();

    let mut start = -1;
    let mut len = -1;
    let fd = unsafe { asset_open_fd(asset, &raw mut start, &raw mut len) };
    assert!(fd >= 0);
    assert_eq!(start, 0);
    assert_eq!(len, 3);
    assert_eq!(unsafe { asset_len(asset) }, 3);

    let mut f = unsafe { File::from_raw_fd(fd) };
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).unwrap();
    assert_eq!(buf, b"one");

    drop(unsafe { Box::from_raw(asset.cast::<FakeAsset>()) });
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn native_window_lock_stub_returns_error() {
    let lock_ptr = libandroid()
        .into_iter()
        .find(|(k, _)| *k == "ANativeWindow_lock")
        .unwrap()
        .1;
    let lock_fn: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int =
        unsafe { std::mem::transmute(lock_ptr) };
    assert_eq!(
        unsafe { lock_fn(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) },
        -1
    );
}

#[test]
fn native_window_and_aconfiguration_track_live_metrics() {
    let _guard = window::test_lock();
    let metrics = Arc::new(jni::WindowMetrics::new(1280, 720, 2.0));
    let _nw = window::register_headless_window(Arc::clone(&metrics));

    let syms: HashMap<&str, *mut c_void> = libandroid().into_iter().collect();
    let from_surface: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(syms["ANativeWindow_fromSurface"]) };
    let acquire: unsafe extern "C" fn(*mut c_void) =
        unsafe { std::mem::transmute(syms["ANativeWindow_acquire"]) };
    let release: unsafe extern "C" fn(*mut c_void) =
        unsafe { std::mem::transmute(syms["ANativeWindow_release"]) };
    let get_w: unsafe extern "C" fn(*mut c_void) -> i32 =
        unsafe { std::mem::transmute(syms["ANativeWindow_getWidth"]) };
    let get_h: unsafe extern "C" fn(*mut c_void) -> i32 =
        unsafe { std::mem::transmute(syms["ANativeWindow_getHeight"]) };
    let cfg_w_dp: unsafe extern "C" fn(*mut c_void) -> i32 =
        unsafe { std::mem::transmute(syms["AConfiguration_getScreenWidthDp"]) };
    let cfg_h_dp: unsafe extern "C" fn(*mut c_void) -> i32 =
        unsafe { std::mem::transmute(syms["AConfiguration_getScreenHeightDp"]) };
    let cfg_density: unsafe extern "C" fn(*mut c_void) -> i32 =
        unsafe { std::mem::transmute(syms["AConfiguration_getDensity"]) };

    let win = unsafe { from_surface(ptr::null_mut(), ptr::null_mut()) };
    assert!(!win.is_null());
    unsafe { acquire(win) };
    assert_eq!(unsafe { get_w(win) }, 1280);
    assert_eq!(unsafe { get_h(win) }, 720);
    assert_eq!(unsafe { cfg_w_dp(ptr::null_mut()) }, 640);
    assert_eq!(unsafe { cfg_h_dp(ptr::null_mut()) }, 360);
    assert_eq!(unsafe { cfg_density(ptr::null_mut()) }, 320);

    assert!(metrics.update(1920, 1080, 1.5));
    assert_eq!(unsafe { get_w(win) }, 1920);
    assert_eq!(unsafe { get_h(win) }, 1080);
    assert_eq!(unsafe { cfg_w_dp(ptr::null_mut()) }, 1280);
    assert_eq!(unsafe { cfg_h_dp(ptr::null_mut()) }, 720);
    assert_eq!(unsafe { cfg_density(ptr::null_mut()) }, 240);

    unsafe {
        release(win);
        release(win);
    }
}
