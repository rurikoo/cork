use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_int, c_void};
use std::ptr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub const ALOOPER_EVENT_INPUT: c_int = 1;

pub(super) const EPOLL_ALOOPER_MAP: &[(i32, c_int)] = &[
    (libc::EPOLLIN, ALOOPER_EVENT_INPUT),
    (libc::EPOLLOUT, 2),
    (libc::EPOLLERR, 4),
    (libc::EPOLLHUP, 8),
];

pub type LooperCallback = Option<unsafe extern "C" fn(c_int, c_int, *mut c_void) -> c_int>;

pub(super) const WAKE_TOKEN: u64 = 0;

pub(super) struct LooperFdEntry {
    pub(super) generation: u64,
    pub(super) ident: c_int,
    pub(super) callback: LooperCallback,
    pub(super) data: *mut c_void,
}

#[derive(Clone, Copy)]
pub(super) struct PendingResponse {
    pub(super) generation: u64,
    pub(super) fd: c_int,
    pub(super) ident: c_int,
    pub(super) events: c_int,
    pub(super) data: *mut c_void,
}

pub(super) struct LooperState {
    pub(super) fds: HashMap<c_int, LooperFdEntry>,
    pub(super) tokens: HashMap<u64, c_int>,
    next_gen: u64,
    pub(super) pending: VecDeque<PendingResponse>,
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
    pub(super) fn pop_valid_pending(&mut self) -> Option<PendingResponse> {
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

pub(super) struct FakeLooper {
    pub(super) epoll_fd: c_int,
    pub(super) wake_fd: c_int,
    pub(super) state: Mutex<LooperState>,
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
    pub(super) fn lock_state(&self) -> MutexGuard<'_, LooperState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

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
    pub(super) static THREAD_LOOPER: RefCell<Option<Arc<FakeLooper>>> = const { RefCell::new(None) };
}

/// prepare an `ALooper` on the calling thread
pub fn prepare_thread_looper() -> Result<(), &'static str> {
    if unsafe { alooper_prepare(0) }.is_null() {
        Err("ALooper_prepare failed")
    } else {
        Ok(())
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

pub(super) unsafe extern "C" fn alooper_for_thread() -> *mut c_void {
    THREAD_LOOPER.with(|cell| {
        cell.borrow()
            .as_ref()
            .map_or(ptr::null_mut(), |l| Arc::as_ptr(l).cast_mut().cast())
    })
}

pub(super) unsafe extern "C" fn alooper_prepare(_opts: c_int) -> *mut c_void {
    THREAD_LOOPER.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = FakeLooper::new();
        }
        slot.as_ref()
            .map_or(ptr::null_mut(), |l| Arc::as_ptr(l).cast_mut().cast())
    })
}

pub(super) unsafe extern "C" fn alooper_acquire(looper: *mut c_void) {
    if !looper.is_null() {
        unsafe { Arc::increment_strong_count(looper.cast::<FakeLooper>()) };
    }
}

pub(super) unsafe extern "C" fn alooper_release(looper: *mut c_void) {
    if !looper.is_null() {
        unsafe { Arc::decrement_strong_count(looper.cast::<FakeLooper>()) };
    }
}

pub(super) unsafe extern "C" fn alooper_wake(looper: *mut c_void) {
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

pub(super) unsafe extern "C" fn alooper_add_fd(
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
    let mut st = l.lock_state();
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

pub(super) fn remove_fd_locked(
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

pub(super) unsafe extern "C" fn alooper_remove_fd(looper: *mut c_void, fd: c_int) -> c_int {
    if looper.is_null() || fd < 0 {
        return -1;
    }
    let l = unsafe { &*looper.cast::<FakeLooper>() };
    let mut st = l.lock_state();
    remove_fd_locked(l, &mut st, fd, None)
}
