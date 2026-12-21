mod slot;
#[cfg(test)]
mod tests;

use std::ffi::{c_int, c_long, c_uint, c_void};
use std::ptr;

use self::slot::{
    AttrBox, CondBox, MutexBox, RwlockBox, SemBox, bionic_mutex_kind, cond_ptr, init_glibc_mutex,
    mutex_ptr, rwlock_ptr,
};
use super::SymTable;

unsafe extern "C" {
    fn sem_clockwait(
        sem: *mut libc::sem_t,
        clockid: libc::clockid_t,
        abs_timeout: *const libc::timespec,
    ) -> c_int;
    fn pthread_mutex_timedlock(
        mutex: *mut libc::pthread_mutex_t,
        abstime: *const libc::timespec,
    ) -> c_int;
    fn pthread_cond_clockwait(
        cond: *mut libc::pthread_cond_t,
        mutex: *mut libc::pthread_mutex_t,
        clockid: libc::clockid_t,
        abstime: *const libc::timespec,
    ) -> c_int;
    fn pthread_rwlock_timedrdlock(
        rwlock: *mut libc::pthread_rwlock_t,
        abstime: *const libc::timespec,
    ) -> c_int;
    fn pthread_rwlock_timedwrlock(
        rwlock: *mut libc::pthread_rwlock_t,
        abstime: *const libc::timespec,
    ) -> c_int;
    fn pthread_attr_getdetachstate(
        attr: *const libc::pthread_attr_t,
        detachstate: *mut c_int,
    ) -> c_int;
    fn pthread_attr_setguardsize(attr: *mut libc::pthread_attr_t, guardsize: usize) -> c_int;
    fn pthread_attr_getguardsize(attr: *const libc::pthread_attr_t, guardsize: *mut usize)
    -> c_int;
}

fn sem_invalid() -> c_int {
    unsafe { *libc::__errno_location() = libc::EINVAL };
    -1
}

pub fn symbols() -> SymTable {
    shims! {
        fn "pthread_mutexattr_init"(a: *mut c_long) -> c_int { if a.is_null() { libc::EINVAL } else { unsafe { *a = 0 }; 0 } },
        stub zero => ["pthread_mutexattr_destroy", "pthread_condattr_destroy", "pthread_atfork"],
        fn "pthread_mutexattr_settype"(a: *mut c_long, k: c_int) -> c_int { if a.is_null() { libc::EINVAL } else { unsafe { *a = c_long::from(k & 3) }; 0 } },
        fn "pthread_mutex_init"(m: *mut c_void, a: *const c_long) -> c_int {
            let kind = if a.is_null() { libc::PTHREAD_MUTEX_NORMAL } else { bionic_mutex_kind(unsafe { *a }) };
            unsafe { MutexBox::alloc_init(m, libc::EINVAL, |ptr| init_glibc_mutex(ptr, kind)) }
        },
        fn "pthread_mutex_destroy"(m: *mut c_void) -> c_int { unsafe { MutexBox::destroy(m, libc::EINVAL, libc::pthread_mutex_destroy) } },
        fn "pthread_mutex_lock"(m: *mut c_void) -> c_int { if m.is_null() { libc::EINVAL } else { unsafe { libc::pthread_mutex_lock(mutex_ptr(m)) } } },
        fn "pthread_mutex_trylock"(m: *mut c_void) -> c_int { if m.is_null() { libc::EINVAL } else { unsafe { libc::pthread_mutex_trylock(mutex_ptr(m)) } } },
        fn "pthread_mutex_timedlock"(m: *mut c_void, ts: *const libc::timespec) -> c_int {
            if m.is_null() || ts.is_null() { libc::EINVAL } else { unsafe { pthread_mutex_timedlock(mutex_ptr(m), ts) } }
        },
        fn "pthread_mutex_unlock"(m: *mut c_void) -> c_int { if m.is_null() { libc::EINVAL } else { unsafe { libc::pthread_mutex_unlock(mutex_ptr(m)) } } },

        fn "pthread_condattr_init"(a: *mut c_long) -> c_int { if a.is_null() { libc::EINVAL } else { unsafe { *a = c_long::from(libc::CLOCK_REALTIME) }; 0 } },
        fn "pthread_condattr_setclock"(a: *mut c_long, clk: libc::clockid_t) -> c_int {
            if a.is_null() || !matches!(clk, libc::CLOCK_REALTIME | libc::CLOCK_MONOTONIC) {
                libc::EINVAL
            } else {
                unsafe { *a = c_long::from(clk) };
                0
            }
        },
        fn "pthread_cond_init"(c: *mut c_void, a: *const c_long) -> c_int {
            unsafe {
                CondBox::alloc_init(c, libc::EINVAL, |ptr| {
                    if a.is_null() {
                        libc::pthread_cond_init(ptr, ptr::null())
                    } else {
                        let mut ga = std::mem::zeroed::<libc::pthread_condattr_t>();
                        let init_rc = libc::pthread_condattr_init(&raw mut ga);
                        if init_rc != 0 {
                            return init_rc;
                        }
                        let clk_rc = libc::pthread_condattr_setclock(&raw mut ga, (*a) as libc::clockid_t);
                        let r = if clk_rc != 0 {
                            clk_rc
                        } else {
                            libc::pthread_cond_init(ptr, &raw const ga)
                        };
                        libc::pthread_condattr_destroy(&raw mut ga);
                        r
                    }
                })
            }
        },
        fn "pthread_cond_destroy"(c: *mut c_void) -> c_int { unsafe { CondBox::destroy(c, libc::EINVAL, libc::pthread_cond_destroy) } },
        fn "pthread_cond_signal"(c: *mut c_void) -> c_int { if c.is_null() { libc::EINVAL } else { unsafe { libc::pthread_cond_signal(cond_ptr(c)) } } },
        fn "pthread_cond_broadcast"(c: *mut c_void) -> c_int { if c.is_null() { libc::EINVAL } else { unsafe { libc::pthread_cond_broadcast(cond_ptr(c)) } } },
        fn "pthread_cond_wait"(c: *mut c_void, m: *mut c_void) -> c_int {
            if c.is_null() || m.is_null() { libc::EINVAL } else { unsafe { libc::pthread_cond_wait(cond_ptr(c), mutex_ptr(m)) } }
        },
        fn "pthread_cond_timedwait"(c: *mut c_void, m: *mut c_void, ts: *const libc::timespec) -> c_int {
            if c.is_null() || m.is_null() || ts.is_null() { libc::EINVAL } else { unsafe { libc::pthread_cond_timedwait(cond_ptr(c), mutex_ptr(m), ts) } }
        },
        fn "pthread_cond_clockwait"(c: *mut c_void, m: *mut c_void, clk: libc::clockid_t, ts: *const libc::timespec) -> c_int {
            if c.is_null() || m.is_null() || ts.is_null() { libc::EINVAL } else { unsafe { pthread_cond_clockwait(cond_ptr(c), mutex_ptr(m), clk, ts) } }
        },

        fn "pthread_rwlock_init"(rw: *mut c_void, _a: *const c_void) -> c_int {
            unsafe { RwlockBox::alloc_init(rw, libc::EINVAL, |ptr| libc::pthread_rwlock_init(ptr, ptr::null())) }
        },
        fn "pthread_rwlock_destroy"(rw: *mut c_void) -> c_int { unsafe { RwlockBox::destroy(rw, libc::EINVAL, libc::pthread_rwlock_destroy) } },
        fn "pthread_rwlock_rdlock"(rw: *mut c_void) -> c_int { if rw.is_null() { libc::EINVAL } else { unsafe { libc::pthread_rwlock_rdlock(rwlock_ptr(rw)) } } },
        fn "pthread_rwlock_tryrdlock"(rw: *mut c_void) -> c_int { if rw.is_null() { libc::EINVAL } else { unsafe { libc::pthread_rwlock_tryrdlock(rwlock_ptr(rw)) } } },
        fn "pthread_rwlock_timedrdlock"(rw: *mut c_void, ts: *const libc::timespec) -> c_int {
            if rw.is_null() || ts.is_null() { libc::EINVAL } else { unsafe { pthread_rwlock_timedrdlock(rwlock_ptr(rw), ts) } }
        },
        fn "pthread_rwlock_wrlock"(rw: *mut c_void) -> c_int { if rw.is_null() { libc::EINVAL } else { unsafe { libc::pthread_rwlock_wrlock(rwlock_ptr(rw)) } } },
        fn "pthread_rwlock_trywrlock"(rw: *mut c_void) -> c_int { if rw.is_null() { libc::EINVAL } else { unsafe { libc::pthread_rwlock_trywrlock(rwlock_ptr(rw)) } } },
        fn "pthread_rwlock_timedwrlock"(rw: *mut c_void, ts: *const libc::timespec) -> c_int {
            if rw.is_null() || ts.is_null() { libc::EINVAL } else { unsafe { pthread_rwlock_timedwrlock(rwlock_ptr(rw), ts) } }
        },
        fn "pthread_rwlock_unlock"(rw: *mut c_void) -> c_int { if rw.is_null() { libc::EINVAL } else { unsafe { libc::pthread_rwlock_unlock(rwlock_ptr(rw)) } } },

        fn "pthread_attr_init"(a: *mut c_void) -> c_int { unsafe { AttrBox::alloc_init(a, libc::EINVAL, |ptr| libc::pthread_attr_init(ptr)) } },
        fn "pthread_attr_destroy"(a: *mut c_void) -> c_int { unsafe { AttrBox::destroy(a, libc::EINVAL, libc::pthread_attr_destroy) } },
        fn "pthread_attr_setdetachstate"(a: *mut c_void, s: c_int) -> c_int { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| libc::pthread_attr_setdetachstate(p, s)) } },
        fn "pthread_attr_getdetachstate"(a: *const c_void, s: *mut c_int) -> c_int {
            if s.is_null() { libc::EINVAL } else { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| pthread_attr_getdetachstate(p, s)) } }
        },
        fn "pthread_attr_setstacksize"(a: *mut c_void, sz: usize) -> c_int { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| libc::pthread_attr_setstacksize(p, sz.max(131_072))) } },
        fn "pthread_attr_getstacksize"(a: *const c_void, sz: *mut usize) -> c_int {
            if sz.is_null() { libc::EINVAL } else { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| libc::pthread_attr_getstacksize(p, sz)) } }
        },
        fn "pthread_attr_setguardsize"(a: *mut c_void, sz: usize) -> c_int { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| pthread_attr_setguardsize(p, sz)) } },
        fn "pthread_attr_getguardsize"(a: *const c_void, sz: *mut usize) -> c_int {
            if sz.is_null() { libc::EINVAL } else { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| pthread_attr_getguardsize(p, sz)) } }
        },
        fn "pthread_attr_setschedparam"(a: *mut c_void, sp: *const libc::sched_param) -> c_int { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| libc::pthread_attr_setschedparam(p, sp)) } },
        fn "pthread_attr_getstack"(a: *const c_void, addr: *mut *mut c_void, sz: *mut usize) -> c_int { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| libc::pthread_attr_getstack(p, addr, sz)) } },
        fn "pthread_getattr_np"(th: libc::pthread_t, a: *mut c_void) -> c_int { unsafe { AttrBox::alloc_init(a, libc::EINVAL, |ptr| libc::pthread_getattr_np(th, ptr)) } },
        fn "pthread_create"(th: *mut libc::pthread_t, a: *const c_void, start: extern "C" fn(*mut c_void) -> *mut c_void, arg: *mut c_void) -> c_int {
            unsafe { libc::pthread_create(th, AttrBox::get(a).unwrap_or(ptr::null_mut()), start, arg) }
        },

        fn "sem_init"(sem: *mut c_void, pshared: c_int, val: c_uint) -> c_int {
            if pshared != 0 {
                unsafe { *libc::__errno_location() = libc::ENOSYS };
                return -1;
            }
            if sem.is_null() {
                return sem_invalid();
            }
            unsafe { SemBox::alloc_init(sem, -1, |ptr| libc::sem_init(ptr, 0, val)) }
        },
        fn "sem_destroy"(sem: *mut c_void) -> c_int {
            if sem.is_null() {
                return sem_invalid();
            }
            unsafe { SemBox::destroy(sem, -1, libc::sem_destroy) }
        },
        fn "sem_wait"(sem: *mut c_void) -> c_int { unsafe { SemBox::get(sem).map_or_else(sem_invalid, |p| libc::sem_wait(p)) } },
        fn "sem_trywait"(sem: *mut c_void) -> c_int { unsafe { SemBox::get(sem).map_or_else(sem_invalid, |p| libc::sem_trywait(p)) } },
        fn "sem_timedwait"(sem: *mut c_void, abs_timeout: *const libc::timespec) -> c_int {
            unsafe { SemBox::get(sem).map_or_else(sem_invalid, |p| libc::sem_timedwait(p, abs_timeout)) }
        },
        fn "sem_clockwait"(sem: *mut c_void, clockid: libc::clockid_t, abs_timeout: *const libc::timespec) -> c_int {
            unsafe { SemBox::get(sem).map_or_else(sem_invalid, |p| sem_clockwait(p, clockid, abs_timeout)) }
        },
        fn "sem_post"(sem: *mut c_void) -> c_int { unsafe { SemBox::get(sem).map_or_else(sem_invalid, |p| libc::sem_post(p)) } },
        fn "sem_getvalue"(sem: *mut c_void, sval: *mut c_int) -> c_int {
            unsafe { SemBox::get(sem).map_or_else(sem_invalid, |p| libc::sem_getvalue(p, sval)) }
        },
    }
}
