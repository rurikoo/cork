use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, VaList, c_char, c_int, c_void};
use std::fs::{self, File};
use std::io::{Seek, SeekFrom};
use std::os::fd::IntoRawFd;
use std::path::PathBuf;
use std::ptr;
use std::sync::{Mutex, OnceLock, RwLock};

use super::SymTable;

pub(crate) const FAKE_NATIVE_WINDOW_ADDR: usize = 0x1003;
pub(crate) const FAKE_WINDOW_WIDTH: i32 = 1280;
pub(crate) const FAKE_WINDOW_HEIGHT: i32 = 720;

static ASSETS_DIR: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

pub fn set_assets_dir(dir: PathBuf) {
    let lock = ASSETS_DIR.get_or_init(|| RwLock::new(None));
    if let Ok(mut guard) = lock.write() {
        *guard = Some(dir);
    }
}

unsafe extern "C" {
    static mut stdout: *mut libc::FILE;
    fn printf(fmt: *const c_char, _: ...) -> c_int;
    fn vprintf(fmt: *const c_char, ap: VaList) -> c_int;
    fn putchar(c: c_int) -> c_int;
}

fn tag_or_default(tag: *const c_char) -> *const c_char {
    if tag.is_null() {
        c"android".as_ptr()
    } else {
        tag
    }
}

unsafe extern "C" fn log_print(
    _prio: c_int,
    tag: *const c_char,
    fmt: *const c_char,
    args: ...
) -> c_int {
    unsafe {
        printf(c"[%s] ".as_ptr(), tag_or_default(tag));
        vprintf(fmt, args);
        putchar(10);
        libc::fflush(stdout);
    }
    0
}

unsafe extern "C" fn log_write(_prio: c_int, tag: *const c_char, text: *const c_char) -> c_int {
    let msg = if text.is_null() { c"".as_ptr() } else { text };
    unsafe {
        printf(c"[%s] %s\n".as_ptr(), tag_or_default(tag), msg);
        libc::fflush(stdout);
    }
    0
}

unsafe extern "C" fn log_vprint(
    _prio: c_int,
    tag: *const c_char,
    fmt: *const c_char,
    ap: VaList,
) -> c_int {
    unsafe {
        printf(c"[%s] ".as_ptr(), tag_or_default(tag));
        vprintf(fmt, ap);
        putchar(10);
        libc::fflush(stdout);
    }
    0
}

unsafe extern "C" fn log_assert(
    cond: *const c_char,
    tag: *const c_char,
    fmt: *const c_char,
    args: ...
) {
    let cond_str = if cond.is_null() { c"".as_ptr() } else { cond };
    unsafe {
        printf(c"[%s] ASSERT(%s): ".as_ptr(), tag_or_default(tag), cond_str);
        if !fmt.is_null() {
            vprintf(fmt, args);
        }
        putchar(10);
        libc::fflush(stdout);
    }
}

pub fn liblog() -> SymTable {
    shims! {
        "__android_log_print" => log_print,
        "__android_log_write" => log_write,
        "__android_log_vprint" => log_vprint,
        fn "__android_log_buf_write"(_id: c_int, prio: c_int, tag: *const c_char, text: *const c_char) -> c_int {
            unsafe { log_write(prio, tag, text) }
        },
        "__android_log_assert" => log_assert,
    }
}

///
// AAssetManager

struct FakeAsset {
    path: PathBuf,
    data: Vec<u8>,
    pos: usize,
}

unsafe extern "C" fn asset_open(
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
    Box::into_raw(Box::new(FakeAsset {
        path: full,
        data,
        pos: 0,
    }))
    .cast()
}

unsafe extern "C" fn asset_read(asset: *mut c_void, buf: *mut c_void, count: usize) -> c_int {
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

unsafe extern "C" fn asset_seek(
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

unsafe extern "C" fn asset_len(asset: *mut c_void) -> libc::off_t {
    if asset.is_null() {
        0
    } else {
        unsafe { &*asset.cast::<FakeAsset>() }.data.len() as libc::off_t
    }
}

unsafe extern "C" fn asset_rem_len(asset: *mut c_void) -> libc::off_t {
    if asset.is_null() {
        0
    } else {
        let a = unsafe { &*asset.cast::<FakeAsset>() };
        a.data.len().saturating_sub(a.pos) as libc::off_t
    }
}

unsafe extern "C" fn asset_open_fd(
    asset: *mut c_void,
    out_start: *mut libc::off_t,
    out_len: *mut libc::off_t,
) -> c_int {
    if asset.is_null() {
        return -1;
    }
    let Ok(mut file) = File::open(&unsafe { &*asset.cast::<FakeAsset>() }.path) else {
        return -1;
    };
    let len = file.seek(SeekFrom::End(0)).unwrap_or(0) as libc::off_t;
    let _ = file.seek(SeekFrom::Start(0));
    if !out_start.is_null() {
        unsafe { *out_start = 0 };
    }
    if !out_len.is_null() {
        unsafe { *out_len = len };
    }
    file.into_raw_fd()
}

///
// ALooper; backed by linux's epoll + eventfd

const ALOOPER_POLL_WAKE: c_int = -1;
const ALOOPER_POLL_CALLBACK: c_int = -2;
const ALOOPER_POLL_TIMEOUT: c_int = -3;
const ALOOPER_POLL_ERROR: c_int = -4;

const EPOLL_ALOOPER_MAP: &[(i32, c_int)] = &[
    (libc::EPOLLIN, 1),
    (libc::EPOLLOUT, 2),
    (libc::EPOLLERR, 4),
    (libc::EPOLLHUP, 8),
];

type LooperCallback = Option<unsafe extern "C" fn(c_int, c_int, *mut c_void) -> c_int>;

struct LooperFdEntry {
    ident: c_int,
    callback: LooperCallback,
    data: *mut c_void,
}

struct FakeLooper {
    epoll_fd: c_int,
    wake_fd: c_int,
    fds: Mutex<HashMap<c_int, LooperFdEntry>>,
}

impl FakeLooper {
    fn new() -> *mut Self {
        let epoll_fd = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        let wake_fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        let mut ev = libc::epoll_event {
            events: libc::EPOLLIN.cast_unsigned(),
            u64: u64::from(wake_fd.cast_unsigned()),
        };
        unsafe { libc::epoll_ctl(epoll_fd, libc::EPOLL_CTL_ADD, wake_fd, &raw mut ev) };
        Box::into_raw(Box::new(Self {
            epoll_fd,
            wake_fd,
            fds: Mutex::new(HashMap::new()),
        }))
    }
}

thread_local! {
    static THREAD_LOOPER: RefCell<*mut FakeLooper> = const { RefCell::new(ptr::null_mut()) };
}

/// prepare an ALooper on the calling thread
pub fn prepare_thread_looper() {
    let _ = unsafe { alooper_prepare(0) };
}

/// polls the current thread's ALooper once and runs ready fd callbacks
pub fn poll_thread_looper(timeout_ms: c_int) -> c_int {
    unsafe {
        alooper_poll_once(
            timeout_ms,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    }
}

unsafe extern "C" fn alooper_for_thread() -> *mut c_void {
    THREAD_LOOPER.with(|cell| (*cell.borrow()).cast())
}

unsafe extern "C" fn alooper_prepare(_opts: c_int) -> *mut c_void {
    THREAD_LOOPER.with(|cell| {
        let mut ptr = cell.borrow_mut();
        if ptr.is_null() {
            *ptr = FakeLooper::new();
        }
        (*ptr).cast()
    })
}

unsafe extern "C" fn alooper_wake(looper: *mut c_void) {
    if looper.is_null() {
        return;
    }
    let val: u64 = 1;
    unsafe {
        libc::write(
            (*looper.cast::<FakeLooper>()).wake_fd,
            (&raw const val).cast(),
            size_of::<u64>(),
        )
    };
}

unsafe extern "C" fn alooper_add_fd(
    looper: *mut c_void,
    fd: c_int,
    ident: c_int,
    events: c_int,
    callback: LooperCallback,
    data: *mut c_void,
) -> c_int {
    if looper.is_null() || fd < 0 {
        return -1;
    }
    let l = unsafe { &*looper.cast::<FakeLooper>() };
    let mut ep_events: u32 = 0;
    for &(ep, al) in &EPOLL_ALOOPER_MAP[..2] {
        if (events & al) != 0 {
            ep_events |= ep.cast_unsigned();
        }
    }
    let mut ev = libc::epoll_event {
        events: ep_events,
        u64: u64::from(fd.cast_unsigned()),
    };
    let mut map = l.fds.lock().unwrap();
    let op = if map.contains_key(&fd) {
        libc::EPOLL_CTL_MOD
    } else {
        libc::EPOLL_CTL_ADD
    };
    if unsafe { libc::epoll_ctl(l.epoll_fd, op, fd, &raw mut ev) } != 0 {
        return -1;
    }
    map.insert(
        fd,
        LooperFdEntry {
            ident,
            callback,
            data,
        },
    );
    1
}

unsafe extern "C" fn alooper_remove_fd(looper: *mut c_void, fd: c_int) -> c_int {
    if looper.is_null() || fd < 0 {
        return -1;
    }
    let l = unsafe { &*looper.cast::<FakeLooper>() };
    if l.fds.lock().unwrap().remove(&fd).is_none() {
        return 0;
    }
    unsafe { libc::epoll_ctl(l.epoll_fd, libc::EPOLL_CTL_DEL, fd, ptr::null_mut()) };
    1
}

unsafe extern "C" fn alooper_poll_once(
    timeout_ms: c_int,
    out_fd: *mut c_int,
    out_events: *mut c_int,
    out_data: *mut *mut c_void,
) -> c_int {
    let looper_ptr = THREAD_LOOPER.with(|cell| *cell.borrow());
    if looper_ptr.is_null() {
        return ALOOPER_POLL_ERROR;
    }
    let l = unsafe { &*looper_ptr };
    let mut events = [libc::epoll_event { events: 0, u64: 0 }; 8];
    let n = unsafe { libc::epoll_wait(l.epoll_fd, events.as_mut_ptr(), 8, timeout_ms) };
    if n < 0 {
        return if unsafe { *libc::__errno_location() } == libc::EINTR {
            ALOOPER_POLL_WAKE
        } else {
            ALOOPER_POLL_ERROR
        };
    }
    let count = usize::try_from(n).unwrap_or(0);
    let mut woke = false;
    for ev in &events[..count] {
        let fd = ev.u64 as c_int;
        if fd == l.wake_fd {
            let mut buf = 0u64;
            unsafe { libc::read(l.wake_fd, (&raw mut buf).cast(), size_of::<u64>()) };
            woke = true;
            continue;
        }
        let mut aevents: c_int = 0;
        for &(ep, al) in EPOLL_ALOOPER_MAP {
            if (ev.events & ep.cast_unsigned()) != 0 {
                aevents |= al;
            }
        }

        let entry = l
            .fds
            .lock()
            .unwrap()
            .get(&fd)
            .map(|e| (e.ident, e.callback, e.data));
        if let Some((ident, cb, data)) = entry {
            if let Some(func) = cb {
                if unsafe { func(fd, aevents, data) } == 0 {
                    unsafe { alooper_remove_fd(looper_ptr.cast(), fd) };
                }
                return ALOOPER_POLL_CALLBACK;
            }
            if !out_fd.is_null() {
                unsafe { *out_fd = fd };
            }
            if !out_events.is_null() {
                unsafe { *out_events = aevents };
            }
            if !out_data.is_null() {
                unsafe { *out_data = data };
            }
            return ident;
        }
    }
    if woke {
        ALOOPER_POLL_WAKE
    } else {
        ALOOPER_POLL_TIMEOUT
    }
}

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
        fn "AConfiguration_getLanguage"(_cfg: *mut c_void, out: *mut c_char) { unsafe { write_two_chars(out, b'e', b'n') }; },
        fn "AConfiguration_getNavHidden"(_cfg: *mut c_void) -> i32 { 1 },
        fn "AConfiguration_getScreenHeightDp"(_cfg: *mut c_void) -> i32 { 540 },
        fn "AConfiguration_getScreenWidthDp"(_cfg: *mut c_void) -> i32 { 960 },
        fn "AConfiguration_getScreenSize"(_cfg: *mut c_void) -> i32 { 2 },

        "ALooper_forThread" => alooper_for_thread,
        "ALooper_prepare" => alooper_prepare,
        "ALooper_pollOnce" => alooper_poll_once,
        "ALooper_pollAll" => alooper_poll_once,
        "ALooper_wake" => alooper_wake,
        "ALooper_addFd" => alooper_add_fd,
        "ALooper_removeFd" => alooper_remove_fd,

        fn "ANativeWindow_fromSurface"(_env: *mut c_void, _surf: *mut c_void) -> *mut c_void { ptr::without_provenance_mut(FAKE_NATIVE_WINDOW_ADDR) },
        fn "ANativeWindow_getWidth"(_w: *mut c_void) -> i32 { FAKE_WINDOW_WIDTH },
        fn "ANativeWindow_getHeight"(_w: *mut c_void) -> i32 { FAKE_WINDOW_HEIGHT },
        fn "ANativeWindow_getFormat"(_w: *mut c_void) -> i32 { 1 },

        stub zero => [
            "AConfiguration_delete", "AConfiguration_fromAssetManager",
            "ALooper_acquire", "ALooper_release",
            "ANativeWindow_acquire", "ANativeWindow_release",
            "ANativeWindow_setBuffersGeometry", "ANativeWindow_lock", "ANativeWindow_unlockAndPost",
            "AHardwareBuffer_acquire", "AHardwareBuffer_release",
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alooper_prepare_wake_and_poll() {
        prepare_thread_looper();
        let looper = unsafe { alooper_for_thread() };
        assert!(!looper.is_null());
        unsafe { alooper_wake(looper) };
        assert_eq!(poll_thread_looper(50), ALOOPER_POLL_WAKE);
        assert_eq!(poll_thread_looper(1), ALOOPER_POLL_TIMEOUT);
    }
}
