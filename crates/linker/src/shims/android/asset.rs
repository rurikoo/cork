use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::{self, File};
use std::io::{Seek, Write};
use std::os::fd::{FromRawFd, IntoRawFd};
use std::path::PathBuf;
use std::ptr;
use std::sync::{OnceLock, RwLock};

static ASSETS_DIR: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

pub fn set_assets_dir(dir: PathBuf) {
    let lock = ASSETS_DIR.get_or_init(|| RwLock::new(None));
    if let Ok(mut guard) = lock.write() {
        *guard = Some(dir);
    }
}

pub(super) struct FakeAsset {
    pub(super) data: Vec<u8>,
    pos: usize,
}

pub(super) unsafe extern "C" fn asset_open(
    _mgr: *mut c_void,
    filename: *const c_char,
    _mode: c_int,
) -> *mut c_void {
    if filename.is_null() {
        return ptr::null_mut();
    }
    let Ok(rel) = unsafe { CStr::from_ptr(filename) }.to_str() else {
        return ptr::null_mut();
    };
    let Some(base) = ASSETS_DIR
        .get()
        .and_then(|l| l.read().ok().and_then(|g| g.clone()))
    else {
        return ptr::null_mut();
    };
    let full = base.join(rel.trim_start_matches('/'));
    let Ok(data) = fs::read(&full) else {
        return ptr::null_mut();
    };
    Box::into_raw(Box::new(FakeAsset { data, pos: 0 })).cast()
}

pub(super) unsafe extern "C" fn asset_read(
    asset: *mut c_void,
    buf: *mut c_void,
    count: usize,
) -> c_int {
    if asset.is_null() || buf.is_null() {
        return -1;
    }
    let a = unsafe { &mut *asset.cast::<FakeAsset>() };
    let n = count.min(a.data.len().saturating_sub(a.pos));
    if n > 0 {
        unsafe { ptr::copy_nonoverlapping(a.data.as_ptr().add(a.pos), buf.cast::<u8>(), n) };
        a.pos += n;
    }
    n as c_int
}

pub(super) unsafe extern "C" fn asset_seek(
    asset: *mut c_void,
    offset: libc::off_t,
    whence: c_int,
) -> libc::off_t {
    if asset.is_null() {
        return -1;
    }
    let a = unsafe { &mut *asset.cast::<FakeAsset>() };
    let base: libc::off_t = match whence {
        libc::SEEK_SET => 0,
        libc::SEEK_CUR => a.pos as libc::off_t,
        libc::SEEK_END => a.data.len() as libc::off_t,
        _ => return -1,
    };
    let Some(next) = base.checked_add(offset) else {
        return -1;
    };
    let Ok(pos) = usize::try_from(next) else {
        return -1;
    };
    a.pos = pos.min(a.data.len());
    a.pos as libc::off_t
}

pub(super) unsafe extern "C" fn asset_len(asset: *mut c_void) -> libc::off_t {
    if asset.is_null() {
        0
    } else {
        unsafe { &*asset.cast::<FakeAsset>() }.data.len() as libc::off_t
    }
}

pub(super) unsafe extern "C" fn asset_rem_len(asset: *mut c_void) -> libc::off_t {
    if asset.is_null() {
        0
    } else {
        let a = unsafe { &*asset.cast::<FakeAsset>() };
        a.data.len().saturating_sub(a.pos) as libc::off_t
    }
}

pub(super) unsafe extern "C" fn asset_open_fd(
    asset: *mut c_void,
    out_start: *mut libc::off_t,
    out_len: *mut libc::off_t,
) -> c_int {
    if asset.is_null() {
        return -1;
    }
    let data = &unsafe { &*asset.cast::<FakeAsset>() }.data;
    let fd = unsafe { libc::memfd_create(c"cork_asset".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return -1;
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    if file.write_all(data).is_err() || file.rewind().is_err() {
        return -1;
    }
    if !out_start.is_null() {
        unsafe { *out_start = 0 };
    }
    if !out_len.is_null() {
        unsafe { *out_len = data.len() as libc::off_t };
    }
    file.into_raw_fd()
}
