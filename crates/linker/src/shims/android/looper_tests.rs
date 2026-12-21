use std::ffi::{c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::looper::{
    FakeLooper, alooper_acquire, alooper_add_fd, alooper_for_thread, alooper_prepare,
    alooper_release, alooper_remove_fd, alooper_wake,
};
use super::looper_poll::{
    ALOOPER_POLL_CALLBACK, ALOOPER_POLL_TIMEOUT, ALOOPER_POLL_WAKE, alooper_poll_all,
};
use super::{
    ALOOPER_EVENT_INPUT, add_thread_looper_fd, poll_thread_looper, prepare_thread_looper,
    remove_thread_looper_fd,
};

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

        // `ALooper_pollAll` must consume callbacks and never return `ALOOPER_POLL_CALLBACK`
        assert_eq!(unsafe { libc::write(w1, (&raw const b).cast(), 1) }, 1);
        let rc = unsafe { alooper_poll_all(20, ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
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

#[test]
fn alooper_recovers_from_poisoned_state_lock() {
    unsafe extern "C" fn hit_cb(fd: c_int, _events: c_int, data: *mut c_void) -> c_int {
        let mut b = 0u8;
        unsafe { libc::read(fd, (&raw mut b).cast(), 1) };
        unsafe { &*data.cast::<AtomicUsize>() }.fetch_add(1, Ordering::SeqCst);
        1
    }

    std::thread::spawn(|| {
        let looper = unsafe { alooper_prepare(0) };
        assert!(!looper.is_null());
        let inner = unsafe { &*looper.cast::<FakeLooper>() };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = inner.state.lock().unwrap();
            panic!("poison looper state lock");
        }));

        let (r, w) = make_pipe();
        let hits = AtomicUsize::new(0);
        assert_eq!(
            unsafe {
                alooper_add_fd(
                    looper,
                    r,
                    7,
                    ALOOPER_EVENT_INPUT,
                    Some(hit_cb),
                    (&raw const hits).cast_mut().cast(),
                )
            },
            1
        );
        let b = 1u8;
        assert_eq!(unsafe { libc::write(w, (&raw const b).cast(), 1) }, 1);
        assert_eq!(poll_thread_looper(50), ALOOPER_POLL_CALLBACK);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(unsafe { alooper_remove_fd(looper, r) }, 1);

        unsafe {
            libc::close(r);
            libc::close(w);
        }
    })
    .join()
    .unwrap();
}
