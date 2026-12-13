use std::ffi::{c_int, c_void};
use std::ptr;
use std::time::{Duration, Instant};

use super::looper::{
    EPOLL_ALOOPER_MAP, PendingResponse, THREAD_LOOPER, WAKE_TOKEN, remove_fd_locked,
};

pub(super) const ALOOPER_POLL_WAKE: c_int = -1;
pub(super) const ALOOPER_POLL_CALLBACK: c_int = -2;
pub(super) const ALOOPER_POLL_TIMEOUT: c_int = -3;
pub(super) const ALOOPER_POLL_ERROR: c_int = -4;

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

pub(super) unsafe extern "C" fn alooper_poll_once(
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

pub(super) unsafe extern "C" fn alooper_poll_all(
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
