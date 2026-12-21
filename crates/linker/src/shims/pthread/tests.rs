use super::*;

#[test]
fn bionic_mutex_and_sem_work_at_4_byte_alignment() {
    #[repr(align(8))]
    struct Storage([u32; 32]);

    let table = symbols();
    let find = |name: &str| table.iter().find(|(k, _)| *k == name).unwrap().1;

    let mut storage = Storage([0; 32]);
    let mutex = unsafe { storage.0.as_mut_ptr().add(1).cast::<c_void>() };
    let lazy_mutex = unsafe { storage.0.as_mut_ptr().add(11).cast::<c_void>() };
    let sem = unsafe { storage.0.as_mut_ptr().add(21).cast::<c_void>() };
    assert_eq!((mutex as usize) % 8, 4);
    assert_eq!((lazy_mutex as usize) % 8, 4);
    assert_eq!((sem as usize) % 8, 4);

    unsafe {
        let init: unsafe extern "C" fn(*mut c_void, *const c_long) -> c_int =
            std::mem::transmute(find("pthread_mutex_init"));
        let lock: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_mutex_lock"));
        let unlock: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_mutex_unlock"));
        let destroy: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_mutex_destroy"));

        assert_eq!(init(mutex, ptr::null()), 0);
        assert_eq!(lock(mutex), 0);
        assert_eq!(unlock(mutex), 0);
        assert_eq!(destroy(mutex), 0);

        // verify pthread_mutex_initializer lazy init without calling pthread_mutex_init first
        assert_eq!(lock(lazy_mutex), 0);
        assert_eq!(unlock(lazy_mutex), 0);
        assert_eq!(destroy(lazy_mutex), 0);

        let sem_init: unsafe extern "C" fn(*mut c_void, c_int, c_uint) -> c_int =
            std::mem::transmute(find("sem_init"));
        let sem_wait: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("sem_wait"));
        let sem_post: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("sem_post"));
        let sem_destroy: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("sem_destroy"));

        assert_eq!(sem_init(sem, 0, 1), 0);
        assert_eq!(sem_wait(sem), 0);
        assert_eq!(sem_post(sem), 0);
        assert_eq!(sem_destroy(sem), 0);
    }
}

#[test]
fn mutex_destroy_keeps_locked_mutex_intact() {
    let table = symbols();
    let find = |name: &str| table.iter().find(|(k, _)| *k == name).unwrap().1;
    let mut storage = [0u32; 16];
    let mutex = storage.as_mut_ptr().cast::<c_void>();

    unsafe {
        let init: unsafe extern "C" fn(*mut c_void, *const c_long) -> c_int =
            std::mem::transmute(find("pthread_mutex_init"));
        let lock: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_mutex_lock"));
        let unlock: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_mutex_unlock"));
        let destroy: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_mutex_destroy"));

        assert_eq!(init(mutex, ptr::null()), 0);
        assert_eq!(lock(mutex), 0);
        let before = MutexBox::get(mutex).unwrap();
        assert_eq!(destroy(mutex), libc::EBUSY);
        assert_eq!(MutexBox::get(mutex), Some(before));
        assert_eq!(unlock(mutex), 0);
        assert_eq!(destroy(mutex), 0);
        assert_eq!(MutexBox::get(mutex), None);
    }
}

#[test]
fn condattr_rejects_unsupported_clock_and_preserves_previous() {
    let table = symbols();
    let find = |name: &str| table.iter().find(|(k, _)| *k == name).unwrap().1;
    let mut attr: c_long = 0;
    let mut cond_storage = [0u32; 16];
    let cond = cond_storage.as_mut_ptr().cast::<c_void>();

    unsafe {
        let attr_init: unsafe extern "C" fn(*mut c_long) -> c_int =
            std::mem::transmute(find("pthread_condattr_init"));
        let setclock: unsafe extern "C" fn(*mut c_long, libc::clockid_t) -> c_int =
            std::mem::transmute(find("pthread_condattr_setclock"));
        let cond_init: unsafe extern "C" fn(*mut c_void, *const c_long) -> c_int =
            std::mem::transmute(find("pthread_cond_init"));
        let cond_destroy: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_cond_destroy"));

        assert_eq!(attr_init(&raw mut attr), 0);
        assert_eq!(setclock(&raw mut attr, libc::CLOCK_MONOTONIC), 0);
        assert_eq!(
            setclock(&raw mut attr, libc::CLOCK_THREAD_CPUTIME_ID),
            libc::EINVAL
        );
        assert_eq!(attr, c_long::from(libc::CLOCK_MONOTONIC));
        assert_eq!(cond_init(cond, &raw const attr), 0);
        assert_eq!(cond_destroy(cond), 0);

        let bad_attr = c_long::from(libc::CLOCK_THREAD_CPUTIME_ID);
        assert_eq!(cond_init(cond, &raw const bad_attr), libc::EINVAL);
        assert_eq!(CondBox::get(cond), None);
    }
}

#[test]
fn sem_rejects_pshared_and_shims_trywait_and_getvalue() {
    let table = symbols();
    let find = |name: &str| table.iter().find(|(k, _)| *k == name).unwrap().1;
    let mut storage = [0u32; 16];
    let sem = storage.as_mut_ptr().cast::<c_void>();

    unsafe {
        let sem_init: unsafe extern "C" fn(*mut c_void, c_int, c_uint) -> c_int =
            std::mem::transmute(find("sem_init"));
        let sem_trywait: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("sem_trywait"));
        let sem_post: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("sem_post"));
        let sem_getvalue: unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int =
            std::mem::transmute(find("sem_getvalue"));
        let sem_destroy: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("sem_destroy"));

        assert_eq!(sem_init(sem, 1, 1), -1);
        assert_eq!(*libc::__errno_location(), libc::ENOSYS);
        assert_eq!(SemBox::get(sem), None);

        assert_eq!(sem_init(sem, 0, 1), 0);
        let mut val = -1;
        assert_eq!(sem_getvalue(sem, &raw mut val), 0);
        assert_eq!(val, 1);
        assert_eq!(sem_trywait(sem), 0);
        assert_eq!(sem_trywait(sem), -1);
        assert_eq!(*libc::__errno_location(), libc::EAGAIN);
        assert_eq!(sem_post(sem), 0);
        assert_eq!(sem_destroy(sem), 0);
    }
}

#[test]
fn extended_pthread_shims_work_on_bionic_slots() {
    let table = symbols();
    let find = |name: &str| table.iter().find(|(k, _)| *k == name).unwrap().1;
    let mut mutex_buf = [0u32; 16];
    let mut cond_buf = [0u32; 16];
    let mut rw_buf = [0u32; 16];
    let mut attr_buf = [0u32; 16];
    let m = mutex_buf.as_mut_ptr().cast::<c_void>();
    let c = cond_buf.as_mut_ptr().cast::<c_void>();
    let rw = rw_buf.as_mut_ptr().cast::<c_void>();
    let a = attr_buf.as_mut_ptr().cast::<c_void>();
    let epoch = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };

    unsafe {
        let m_timedlock: unsafe extern "C" fn(*mut c_void, *const libc::timespec) -> c_int =
            std::mem::transmute(find("pthread_mutex_timedlock"));
        let m_unlock: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_mutex_unlock"));
        let m_destroy: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_mutex_destroy"));
        let c_clockwait: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            libc::clockid_t,
            *const libc::timespec,
        ) -> c_int = std::mem::transmute(find("pthread_cond_clockwait"));
        let c_destroy: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_cond_destroy"));
        let rw_tryrd: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_rwlock_tryrdlock"));
        let rw_trywr: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_rwlock_trywrlock"));
        let rw_timedrd: unsafe extern "C" fn(*mut c_void, *const libc::timespec) -> c_int =
            std::mem::transmute(find("pthread_rwlock_timedrdlock"));
        let rw_timedwr: unsafe extern "C" fn(*mut c_void, *const libc::timespec) -> c_int =
            std::mem::transmute(find("pthread_rwlock_timedwrlock"));
        let rw_unlock: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_rwlock_unlock"));
        let rw_destroy: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_rwlock_destroy"));
        let a_init: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_attr_init"));
        let a_setdetach: unsafe extern "C" fn(*mut c_void, c_int) -> c_int =
            std::mem::transmute(find("pthread_attr_setdetachstate"));
        let a_getdetach: unsafe extern "C" fn(*const c_void, *mut c_int) -> c_int =
            std::mem::transmute(find("pthread_attr_getdetachstate"));
        let a_setstack: unsafe extern "C" fn(*mut c_void, usize) -> c_int =
            std::mem::transmute(find("pthread_attr_setstacksize"));
        let a_getstack: unsafe extern "C" fn(*const c_void, *mut usize) -> c_int =
            std::mem::transmute(find("pthread_attr_getstacksize"));
        let a_setguard: unsafe extern "C" fn(*mut c_void, usize) -> c_int =
            std::mem::transmute(find("pthread_attr_setguardsize"));
        let a_getguard: unsafe extern "C" fn(*const c_void, *mut usize) -> c_int =
            std::mem::transmute(find("pthread_attr_getguardsize"));
        let a_destroy: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_attr_destroy"));

        assert_eq!(m_timedlock(m, &raw const epoch), 0);
        assert_eq!(
            c_clockwait(c, m, libc::CLOCK_MONOTONIC, &raw const epoch),
            libc::ETIMEDOUT
        );
        assert_eq!(m_unlock(m), 0);
        assert_eq!(c_destroy(c), 0);
        assert_eq!(m_destroy(m), 0);

        assert_eq!(rw_tryrd(rw), 0);
        assert_eq!(rw_trywr(rw), libc::EBUSY);
        assert_eq!(rw_timedwr(rw, &raw const epoch), libc::ETIMEDOUT);
        assert_eq!(rw_unlock(rw), 0);
        assert_eq!(rw_timedrd(rw, &raw const epoch), 0);
        assert_eq!(rw_unlock(rw), 0);
        assert_eq!(rw_destroy(rw), 0);

        assert_eq!(a_init(a), 0);
        assert_eq!(a_setdetach(a, libc::PTHREAD_CREATE_DETACHED), 0);
        let mut detach = 0;
        assert_eq!(a_getdetach(a, &raw mut detach), 0);
        assert_eq!(detach, libc::PTHREAD_CREATE_DETACHED);
        assert_eq!(a_setstack(a, 262_144), 0);
        let mut stack = 0;
        assert_eq!(a_getstack(a, &raw mut stack), 0);
        assert_eq!(stack, 262_144);
        assert_eq!(a_setguard(a, 8192), 0);
        let mut guard = 0;
        assert_eq!(a_getguard(a, &raw mut guard), 0);
        assert_eq!(guard, 8192);
        assert_eq!(a_destroy(a), 0);
    }
}

#[test]
fn pthread_lazy_init_and_destroy_recover_after_lock_poison() {
    let mut panic_slot = [0u32; 16];
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        MutexBox::get_or_init(panic_slot.as_mut_ptr().cast::<c_void>(), |_, _| {
            panic!("poison pthread lazy-init lock");
        });
    }));

    let table = symbols();
    let find = |name: &str| table.iter().find(|(k, _)| *k == name).unwrap().1;
    let mut storage = [0u32; 16];
    let mutex = storage.as_mut_ptr().cast::<c_void>();

    unsafe {
        let lock: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_mutex_lock"));
        let unlock: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_mutex_unlock"));
        let destroy: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(find("pthread_mutex_destroy"));

        assert_eq!(lock(mutex), 0);
        assert_eq!(unlock(mutex), 0);
        assert_eq!(destroy(mutex), 0);
    }
}
