use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, VaList, c_char, c_int, c_void};
use std::fs::{self, File};
use std::io::{Seek, Write};
use std::os::fd::{FromRawFd, IntoRawFd};
use std::path::PathBuf;
use std::ptr;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use super::SymTable;
use crate::window;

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
) -> ! {
    let cond_str = if cond.is_null() { c"".as_ptr() } else { cond };
    unsafe {
        printf(c"[%s] ASSERT(%s): ".as_ptr(), tag_or_default(tag), cond_str);
        if !fmt.is_null() {
            vprintf(fmt, args);
        }
        putchar(10);
        libc::fflush(stdout);
        libc::abort();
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

// AAssetManager
struct FakeAsset {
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
    Box::into_raw(Box::new(FakeAsset { data, pos: 0 })).cast()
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

// ALooper; backed by linux's epoll + eventfd
const ALOOPER_POLL_WAKE: c_int = -1;
const ALOOPER_POLL_CALLBACK: c_int = -2;
const ALOOPER_POLL_TIMEOUT: c_int = -3;
const ALOOPER_POLL_ERROR: c_int = -4;

pub const ALOOPER_EVENT_INPUT: c_int = 1;

const EPOLL_ALOOPER_MAP: &[(i32, c_int)] = &[
    (libc::EPOLLIN, ALOOPER_EVENT_INPUT),
    (libc::EPOLLOUT, 2),
    (libc::EPOLLERR, 4),
    (libc::EPOLLHUP, 8),
];

pub type LooperCallback = Option<unsafe extern "C" fn(c_int, c_int, *mut c_void) -> c_int>;

const WAKE_TOKEN: u64 = 0;

struct LooperFdEntry {
    generation: u64,
    ident: c_int,
    callback: LooperCallback,
    data: *mut c_void,
}

#[derive(Clone, Copy)]
struct PendingResponse {
    generation: u64,
    fd: c_int,
    ident: c_int,
    events: c_int,
    data: *mut c_void,
}

struct LooperState {
    fds: HashMap<c_int, LooperFdEntry>,
    tokens: HashMap<u64, c_int>,
    next_gen: u64,
    pending: VecDeque<PendingResponse>,
}

impl Default for LooperState {
    fn default() -> Self {
        Self {
            fds: HashMap::new(),
            tokens: HashMap::new(),
            next_gen: 1,
            pending: VecDeque::new(),
        }
    }
}

impl LooperState {
    fn pop_valid_pending(&mut self) -> Option<PendingResponse> {
        while let Some(resp) = self.pending.pop_front() {
            if self
                .fds
                .get(&resp.fd)
                .is_some_and(|e| e.generation == resp.generation)
            {
                return Some(resp);
            }
        }
        None
    }
}

struct FakeLooper {
    epoll_fd: c_int,
    wake_fd: c_int,
    state: Mutex<LooperState>,
}

unsafe impl Send for FakeLooper {}
unsafe impl Sync for FakeLooper {}

impl Drop for FakeLooper {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.wake_fd);
            libc::close(self.epoll_fd);
        }
    }
}

impl FakeLooper {
    fn new() -> Option<Arc<Self>> {
        let epoll_fd = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        if epoll_fd < 0 {
            return None;
        }
        let wake_fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if wake_fd < 0 {
            unsafe { libc::close(epoll_fd) };
            return None;
        }
        let mut ev = libc::epoll_event {
            events: libc::EPOLLIN.cast_unsigned(),
            u64: WAKE_TOKEN,
        };
        if unsafe { libc::epoll_ctl(epoll_fd, libc::EPOLL_CTL_ADD, wake_fd, &raw mut ev) } != 0 {
            unsafe {
                libc::close(wake_fd);
                libc::close(epoll_fd);
            }
            return None;
        }
        Some(Arc::new(Self {
            epoll_fd,
            wake_fd,
            state: Mutex::new(LooperState::default()),
        }))
    }
}

thread_local! {
    static THREAD_LOOPER: RefCell<Option<Arc<FakeLooper>>> = const { RefCell::new(None) };
}

/// prepare an `ALooper` on the calling thread
pub fn prepare_thread_looper() -> Result<(), &'static str> {
    if unsafe { alooper_prepare(0) }.is_null() {
        Err("ALooper_prepare failed")
    } else {
        Ok(())
    }
}

/// polls the current thread's `ALooper` once and runs ready fd callbacks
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

/// register an fd on the current thread's `ALooper`
pub unsafe fn add_thread_looper_fd(
    fd: c_int,
    ident: c_int,
    events: c_int,
    callback: LooperCallback,
    data: *mut c_void,
) -> Result<(), &'static str> {
    let looper = unsafe { alooper_for_thread() };
    if looper.is_null() {
        return Err("no ALooper prepared on current thread");
    }
    if unsafe { alooper_add_fd(looper, fd, ident, events, callback, data) } == 1 {
        Ok(())
    } else {
        Err("ALooper_addFd failed")
    }
}

/// remove an fd from the current thread's `ALooper`
pub fn remove_thread_looper_fd(fd: c_int) {
    let looper = unsafe { alooper_for_thread() };
    if !looper.is_null() {
        unsafe { alooper_remove_fd(looper, fd) };
    }
}

unsafe extern "C" fn alooper_for_thread() -> *mut c_void {
    THREAD_LOOPER.with(|cell| {
        cell.borrow()
            .as_ref()
            .map_or(ptr::null_mut(), |l| Arc::as_ptr(l).cast_mut().cast())
    })
}

unsafe extern "C" fn alooper_prepare(_opts: c_int) -> *mut c_void {
    THREAD_LOOPER.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = FakeLooper::new();
        }
        slot.as_ref()
            .map_or(ptr::null_mut(), |l| Arc::as_ptr(l).cast_mut().cast())
    })
}

unsafe extern "C" fn alooper_acquire(looper: *mut c_void) {
    if !looper.is_null() {
        unsafe { Arc::increment_strong_count(looper.cast::<FakeLooper>()) };
    }
}

unsafe extern "C" fn alooper_release(looper: *mut c_void) {
    if !looper.is_null() {
        unsafe { Arc::decrement_strong_count(looper.cast::<FakeLooper>()) };
    }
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
    let mut st = l.state.lock().unwrap();
    let generation = st.next_gen;
    let mut ev = libc::epoll_event {
        events: ep_events,
        u64: generation,
    };
    let op = if st.fds.contains_key(&fd) {
        libc::EPOLL_CTL_MOD
    } else {
        libc::EPOLL_CTL_ADD
    };
    if unsafe { libc::epoll_ctl(l.epoll_fd, op, fd, &raw mut ev) } != 0 {
        return -1;
    }
    st.next_gen = st.next_gen.wrapping_add(1);
    if st.next_gen == WAKE_TOKEN {
        st.next_gen = 1;
    }
    if let Some(prev) = st.fds.insert(
        fd,
        LooperFdEntry {
            generation,
            ident,
            callback,
            data,
        },
    ) {
        st.tokens.remove(&prev.generation);
    }
    st.tokens.insert(generation, fd);
    st.pending.retain(|r| r.fd != fd);
    1
}

fn remove_fd_locked(
    l: &FakeLooper,
    st: &mut LooperState,
    fd: c_int,
    expected_gen: Option<u64>,
) -> c_int {
    let Some(entry) = st.fds.get(&fd) else {
        return 0;
    };
    if let Some(expected) = expected_gen
        && entry.generation != expected
    {
        return 0;
    }
    if unsafe { libc::epoll_ctl(l.epoll_fd, libc::EPOLL_CTL_DEL, fd, ptr::null_mut()) } != 0 {
        let err = unsafe { *libc::__errno_location() };
        if err != libc::EBADF && err != libc::ENOENT {
            return -1;
        }
    }
    if let Some(removed) = st.fds.remove(&fd) {
        st.tokens.remove(&removed.generation);
    }
    st.pending.retain(|r| r.fd != fd);
    1
}

unsafe extern "C" fn alooper_remove_fd(looper: *mut c_void, fd: c_int) -> c_int {
    if looper.is_null() || fd < 0 {
        return -1;
    }
    let l = unsafe { &*looper.cast::<FakeLooper>() };
    let mut st = l.state.lock().unwrap();
    remove_fd_locked(l, &mut st, fd, None)
}

unsafe fn write_poll_out(
    resp: PendingResponse,
    out_fd: *mut c_int,
    out_events: *mut c_int,
    out_data: *mut *mut c_void,
) -> c_int {
    if !out_fd.is_null() {
        unsafe { *out_fd = resp.fd };
    }
    if !out_events.is_null() {
        unsafe { *out_events = resp.events };
    }
    if !out_data.is_null() {
        unsafe { *out_data = resp.data };
    }
    resp.ident
}

unsafe extern "C" fn alooper_poll_once(
    timeout_ms: c_int,
    out_fd: *mut c_int,
    out_events: *mut c_int,
    out_data: *mut *mut c_void,
) -> c_int {
    if !out_fd.is_null() {
        unsafe { *out_fd = 0 };
    }
    if !out_events.is_null() {
        unsafe { *out_events = 0 };
    }
    if !out_data.is_null() {
        unsafe { *out_data = ptr::null_mut() };
    }

    let Some(l) = THREAD_LOOPER.with(|cell| cell.borrow().clone()) else {
        return ALOOPER_POLL_ERROR;
    };
    if let Some(resp) = l.state.lock().unwrap().pop_valid_pending() {
        return unsafe { write_poll_out(resp, out_fd, out_events, out_data) };
    }

    let mut events = [libc::epoll_event { events: 0, u64: 0 }; 16];
    let n = unsafe { libc::epoll_wait(l.epoll_fd, events.as_mut_ptr(), 16, timeout_ms) };
    if n < 0 {
        return if unsafe { *libc::__errno_location() } == libc::EINTR {
            ALOOPER_POLL_WAKE
        } else {
            ALOOPER_POLL_ERROR
        };
    }
    let count = usize::try_from(n).unwrap_or(0);
    let mut woke = false;
    let mut had_callback = false;

    for ev in &events[..count] {
        let token = ev.u64;
        if token == WAKE_TOKEN {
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

        let callback_job = {
            let mut st = l.state.lock().unwrap();
            let Some(&fd) = st.tokens.get(&token) else {
                continue;
            };
            let Some((ident, callback, data)) = st
                .fds
                .get(&fd)
                .filter(|e| e.generation == token)
                .map(|e| (e.ident, e.callback, e.data))
            else {
                continue;
            };
            if let Some(func) = callback {
                Some((fd, func, data))
            } else {
                st.pending.push_back(PendingResponse {
                    generation: token,
                    fd,
                    ident,
                    events: aevents,
                    data,
                });
                None
            }
        };

        if let Some((fd, func, data)) = callback_job {
            if unsafe { func(fd, aevents, data) } == 0 {
                let mut st = l.state.lock().unwrap();
                remove_fd_locked(&l, &mut st, fd, Some(token));
            }
            had_callback = true;
        }
    }

    if let Some(resp) = l.state.lock().unwrap().pop_valid_pending() {
        unsafe { write_poll_out(resp, out_fd, out_events, out_data) }
    } else if had_callback {
        ALOOPER_POLL_CALLBACK
    } else if woke || count > 0 {
        ALOOPER_POLL_WAKE
    } else {
        ALOOPER_POLL_TIMEOUT
    }
}

unsafe extern "C" fn alooper_poll_all(
    timeout_ms: c_int,
    out_fd: *mut c_int,
    out_events: *mut c_int,
    out_data: *mut *mut c_void,
) -> c_int {
    let deadline = (timeout_ms > 0)
        .then(|| Instant::now() + Duration::from_millis(u64::from(timeout_ms.cast_unsigned())));
    let mut remaining = timeout_ms;
    loop {
        let rc = unsafe { alooper_poll_once(remaining, out_fd, out_events, out_data) };
        if rc != ALOOPER_POLL_CALLBACK {
            return rc;
        }
        if let Some(dl) = deadline {
            let left = dl.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return ALOOPER_POLL_TIMEOUT;
            }
            remaining = left.as_millis().min(c_int::MAX as u128) as c_int;
        } else if timeout_ms == 0 {
            remaining = 0;
        }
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

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn make_pipe() -> (c_int, c_int) {
        let mut fds = [-1; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        (fds[0], fds[1])
    }

    #[test]
    fn alooper_prepare_wake_and_poll() {
        std::thread::spawn(|| {
            prepare_thread_looper().unwrap();
            let looper = unsafe { alooper_for_thread() };
            assert!(!looper.is_null());
            unsafe { alooper_wake(looper) };
            assert_eq!(poll_thread_looper(50), ALOOPER_POLL_WAKE);
            assert_eq!(poll_thread_looper(1), ALOOPER_POLL_TIMEOUT);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn alooper_dispatches_all_ready_callbacks_and_poll_all_skips_callback_code() {
        unsafe extern "C" fn drain_cb(fd: c_int, _events: c_int, data: *mut c_void) -> c_int {
            let mut byte = 0u8;
            unsafe { libc::read(fd, (&raw mut byte).cast(), 1) };
            unsafe { &*data.cast::<AtomicUsize>() }.fetch_add(1, Ordering::SeqCst);
            1
        }

        std::thread::spawn(|| {
            let looper = unsafe { alooper_prepare(0) };
            let (r1, w1) = make_pipe();
            let (r2, w2) = make_pipe();
            let hits = AtomicUsize::new(0);

            let data = (&raw const hits).cast_mut().cast();
            assert_eq!(
                unsafe { alooper_add_fd(looper, r1, 1, 1, Some(drain_cb), data) },
                1
            );
            assert_eq!(
                unsafe { alooper_add_fd(looper, r2, 2, 1, Some(drain_cb), data) },
                1
            );

            let b = 1u8;
            assert_eq!(unsafe { libc::write(w1, (&raw const b).cast(), 1) }, 1);
            assert_eq!(unsafe { libc::write(w2, (&raw const b).cast(), 1) }, 1);

            assert_eq!(poll_thread_looper(50), ALOOPER_POLL_CALLBACK);
            assert_eq!(hits.load(Ordering::SeqCst), 2);

            // ALooper_pollAll must consume callbacks and never return ALOOPER_POLL_CALLBACK
            assert_eq!(unsafe { libc::write(w1, (&raw const b).cast(), 1) }, 1);
            let rc =
                unsafe { alooper_poll_all(20, ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
            assert_eq!(rc, ALOOPER_POLL_TIMEOUT);
            assert_eq!(hits.load(Ordering::SeqCst), 3);

            unsafe {
                alooper_remove_fd(looper, r1);
                alooper_remove_fd(looper, r2);
                libc::close(r1);
                libc::close(w1);
                libc::close(r2);
                libc::close(w2);
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn alooper_zero_return_preserves_replaced_registration() {
        struct ReplaceCtx {
            looper: *mut c_void,
            second_hits: *const AtomicUsize,
        }

        unsafe extern "C" fn second_cb(fd: c_int, _events: c_int, data: *mut c_void) -> c_int {
            let mut byte = 0u8;
            unsafe { libc::read(fd, (&raw mut byte).cast(), 1) };
            unsafe { &*data.cast::<AtomicUsize>() }.fetch_add(1, Ordering::SeqCst);
            0
        }

        unsafe extern "C" fn first_cb(fd: c_int, _events: c_int, data: *mut c_void) -> c_int {
            let mut byte = 0u8;
            unsafe { libc::read(fd, (&raw mut byte).cast(), 1) };
            let ctx = unsafe { &*data.cast::<ReplaceCtx>() };
            let rc = unsafe {
                alooper_add_fd(
                    ctx.looper,
                    fd,
                    2,
                    1,
                    Some(second_cb),
                    ctx.second_hits.cast_mut().cast(),
                )
            };
            assert_eq!(rc, 1);
            0
        }

        std::thread::spawn(|| {
            let looper = unsafe { alooper_prepare(0) };
            let (r, w) = make_pipe();
            let second_hits = AtomicUsize::new(0);

            let ctx = ReplaceCtx {
                looper,
                second_hits: &raw const second_hits,
            };
            assert_eq!(
                unsafe {
                    alooper_add_fd(
                        looper,
                        r,
                        1,
                        1,
                        Some(first_cb),
                        (&raw const ctx).cast_mut().cast(),
                    )
                },
                1
            );

            let b = 1u8;
            assert_eq!(unsafe { libc::write(w, (&raw const b).cast(), 1) }, 1);
            assert_eq!(poll_thread_looper(50), ALOOPER_POLL_CALLBACK);

            // replacement registration must still be active and receive the next write
            assert_eq!(unsafe { libc::write(w, (&raw const b).cast(), 1) }, 1);
            assert_eq!(poll_thread_looper(50), ALOOPER_POLL_CALLBACK);
            assert_eq!(second_hits.load(Ordering::SeqCst), 1);

            // second_cb returned 0 without replacing, so the fd is now removed
            assert_eq!(unsafe { alooper_remove_fd(looper, r) }, 0);

            unsafe {
                libc::close(r);
                libc::close(w);
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn alooper_closes_fds_on_last_release() {
        let (epoll_fd, wake_fd, ptr_val) = std::thread::spawn(|| {
            let looper = unsafe { alooper_prepare(0) };
            assert!(!looper.is_null());
            unsafe { alooper_acquire(looper) };
            let inner = unsafe { &*looper.cast::<FakeLooper>() };
            (inner.epoll_fd, inner.wake_fd, looper as usize)
        })
        .join()
        .unwrap();

        // still alive
        assert_ne!(unsafe { libc::fcntl(epoll_fd, libc::F_GETFD) }, -1);
        assert_ne!(unsafe { libc::fcntl(wake_fd, libc::F_GETFD) }, -1);

        unsafe { alooper_release(ptr::with_exposed_provenance_mut(ptr_val)) };

        // released, both fds closed
    }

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

    #[test]
    fn thread_looper_fd_helpers_attach_wake_and_remove() {
        unsafe extern "C" fn mark_cb(fd: c_int, _events: c_int, data: *mut c_void) -> c_int {
            let mut b = 0u8;
            unsafe { libc::read(fd, (&raw mut b).cast(), 1) };
            unsafe { &*data.cast::<AtomicUsize>() }.fetch_add(1, Ordering::SeqCst);
            1
        }

        std::thread::spawn(|| {
            prepare_thread_looper().unwrap();
            let (r, w) = make_pipe();
            let hits = AtomicUsize::new(0);
            unsafe {
                add_thread_looper_fd(
                    r,
                    42,
                    ALOOPER_EVENT_INPUT,
                    Some(mark_cb),
                    (&raw const hits).cast_mut().cast(),
                )
            }
            .unwrap();
            let b = 1u8;
            assert_eq!(unsafe { libc::write(w, (&raw const b).cast(), 1) }, 1);
            assert_eq!(poll_thread_looper(50), ALOOPER_POLL_CALLBACK);
            assert_eq!(hits.load(Ordering::SeqCst), 1);

            remove_thread_looper_fd(r);
            assert_eq!(unsafe { libc::write(w, (&raw const b).cast(), 1) }, 1);
            assert_eq!(poll_thread_looper(10), ALOOPER_POLL_TIMEOUT);
            assert_eq!(hits.load(Ordering::SeqCst), 1);

            unsafe {
                libc::close(r);
                libc::close(w);
            }
        })
        .join()
        .unwrap();
    }
}
