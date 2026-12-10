use std::ffi::{c_int, c_long, c_uint, c_void};
use std::marker::PhantomData;
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use super::SymTable;

const MAGIC_MUTEX: u32 = 0x4d54_5831;
const MAGIC_COND: u32 = 0x434e_4431;
const MAGIC_RWLOCK: u32 = 0x5257_4c31;
const MAGIC_ATTR: u32 = 0x4154_5231;
const MAGIC_SEM: u32 = 0x5345_4d31;

static PTHREAD_LAZY_INIT_LOCK: Mutex<()> = Mutex::new(());

/// matches bionic's 4-byte 'int32_t __private[]' alignment;
/// note: do not use 8-byte atomics
#[repr(C)]
struct BionicSlot {
    init_word: AtomicU32,
    ptr_lo: AtomicU32,
    ptr_hi: AtomicU32,
    magic: AtomicU32,
}

impl BionicSlot {
    fn load_ptr(&self, expected: u32) -> Option<usize> {
        if self.magic.load(Ordering::Acquire) != expected {
            return None;
        }
        let lo = u64::from(self.ptr_lo.load(Ordering::Relaxed));
        let hi = u64::from(self.ptr_hi.load(Ordering::Relaxed));
        Some(((hi << 32) | lo) as usize)
    }

    fn store_ptr(&self, addr: usize, magic: u32) {
        let v = addr as u64;
        self.ptr_lo.store(v as u32, Ordering::Relaxed);
        self.ptr_hi.store((v >> 32) as u32, Ordering::Relaxed);
        self.magic.store(magic, Ordering::Release);
    }

    fn take_ptr(&self, expected: u32) -> Option<usize> {
        if self.magic.swap(0, Ordering::AcqRel) != expected {
            return None;
        }
        let lo = u64::from(self.ptr_lo.swap(0, Ordering::Relaxed));
        let hi = u64::from(self.ptr_hi.swap(0, Ordering::Relaxed));
        let addr = ((hi << 32) | lo) as usize;
        (addr != 0).then_some(addr)
    }
}

struct Boxed<T, const MAGIC: u32>(PhantomData<T>);

impl<T, const MAGIC: u32> Boxed<T, MAGIC> {
    unsafe fn get(bionic: *const c_void) -> Option<*mut T> {
        if bionic.is_null() {
            return None;
        }
        let slot = unsafe { &*bionic.cast::<BionicSlot>() };
        slot.load_ptr(MAGIC).map(|addr| addr as *mut T)
    }

    unsafe fn alloc_init(
        bionic: *mut c_void,
        null_err: c_int,
        init: impl FnOnce(*mut T) -> c_int,
    ) -> c_int {
        if bionic.is_null() {
            return null_err;
        }
        let boxed = Box::into_raw(Box::new(unsafe { std::mem::zeroed::<T>() }));
        let rc = init(boxed);
        if rc == 0 {
            unsafe { &*bionic.cast::<BionicSlot>() }.store_ptr(boxed as usize, MAGIC);
        } else {
            drop(unsafe { Box::from_raw(boxed) });
        }
        rc
    }

    unsafe fn get_or_init(bionic: *mut c_void, init: impl FnOnce(u32, *mut T)) -> *mut T {
        let slot = unsafe { &*bionic.cast::<BionicSlot>() };
        if let Some(addr) = slot.load_ptr(MAGIC) {
            return addr as *mut T;
        }
        let _guard = PTHREAD_LAZY_INIT_LOCK.lock().unwrap();
        if let Some(addr) = slot.load_ptr(MAGIC) {
            return addr as *mut T;
        }
        let init_word = slot.init_word.load(Ordering::Relaxed);
        let boxed = Box::into_raw(Box::new(unsafe { std::mem::zeroed::<T>() }));
        init(init_word, boxed);
        slot.store_ptr(boxed as usize, MAGIC);
        boxed
    }

    unsafe fn destroy(
        bionic: *mut c_void,
        null_err: c_int,
        f: unsafe extern "C" fn(*mut T) -> c_int,
    ) -> c_int {
        if bionic.is_null() {
            return null_err;
        }
        if let Some(addr) = unsafe { &*bionic.cast::<BionicSlot>() }.take_ptr(MAGIC) {
            let ptr = addr as *mut T;
            let rc = unsafe { f(ptr) };
            drop(unsafe { Box::from_raw(ptr) });
            return rc;
        }
        0
    }
}

type MutexBox = Boxed<libc::pthread_mutex_t, MAGIC_MUTEX>;
type CondBox = Boxed<libc::pthread_cond_t, MAGIC_COND>;
type RwlockBox = Boxed<libc::pthread_rwlock_t, MAGIC_RWLOCK>;
type AttrBox = Boxed<libc::pthread_attr_t, MAGIC_ATTR>;
type SemBox = Boxed<libc::sem_t, MAGIC_SEM>;

fn bionic_mutex_kind(raw: c_long) -> c_int {
    match raw & 3 {
        1 => libc::PTHREAD_MUTEX_RECURSIVE,
        2 => libc::PTHREAD_MUTEX_ERRORCHECK,
        _ => libc::PTHREAD_MUTEX_NORMAL,
    }
}

unsafe fn init_glibc_mutex(m: *mut libc::pthread_mutex_t, kind: c_int) -> c_int {
    unsafe {
        let mut attr = std::mem::zeroed::<libc::pthread_mutexattr_t>();
        libc::pthread_mutexattr_init(&raw mut attr);
        libc::pthread_mutexattr_settype(&raw mut attr, kind);
        let rc = libc::pthread_mutex_init(m, &raw const attr);
        libc::pthread_mutexattr_destroy(&raw mut attr);
        rc
    }
}

unsafe fn mutex_ptr(m: *mut c_void) -> *mut libc::pthread_mutex_t {
    unsafe {
        MutexBox::get_or_init(m, |init_word, ptr| {
            let _ = init_glibc_mutex(ptr, bionic_mutex_kind(c_long::from(init_word >> 14)));
        })
    }
}

unsafe fn cond_ptr(c: *mut c_void) -> *mut libc::pthread_cond_t {
    unsafe {
        CondBox::get_or_init(c, |_, ptr| {
            libc::pthread_cond_init(ptr, ptr::null());
        })
    }
}

unsafe fn rwlock_ptr(rw: *mut c_void) -> *mut libc::pthread_rwlock_t {
    unsafe {
        RwlockBox::get_or_init(rw, |_, ptr| {
            libc::pthread_rwlock_init(ptr, ptr::null());
        })
    }
}

pub fn symbols() -> SymTable {
    shims! {
        fn "pthread_mutexattr_init"(a: *mut c_long) -> c_int { if a.is_null() { libc::EINVAL } else { unsafe { *a = 0 }; 0 } },
        stub zero => ["pthread_mutexattr_destroy", "pthread_condattr_destroy"],
        fn "pthread_mutexattr_settype"(a: *mut c_long, k: c_int) -> c_int { if a.is_null() { libc::EINVAL } else { unsafe { *a = c_long::from(k & 3) }; 0 } },
        fn "pthread_mutex_init"(m: *mut c_void, a: *const c_long) -> c_int {
            let kind = if a.is_null() { libc::PTHREAD_MUTEX_NORMAL } else { bionic_mutex_kind(unsafe { *a }) };
            unsafe { MutexBox::alloc_init(m, libc::EINVAL, |ptr| init_glibc_mutex(ptr, kind)) }
        },
        fn "pthread_mutex_destroy"(m: *mut c_void) -> c_int { unsafe { MutexBox::destroy(m, libc::EINVAL, libc::pthread_mutex_destroy) } },
        fn "pthread_mutex_lock"(m: *mut c_void) -> c_int { if m.is_null() { libc::EINVAL } else { unsafe { libc::pthread_mutex_lock(mutex_ptr(m)) } } },
        fn "pthread_mutex_trylock"(m: *mut c_void) -> c_int { if m.is_null() { libc::EINVAL } else { unsafe { libc::pthread_mutex_trylock(mutex_ptr(m)) } } },
        fn "pthread_mutex_unlock"(m: *mut c_void) -> c_int { if m.is_null() { libc::EINVAL } else { unsafe { libc::pthread_mutex_unlock(mutex_ptr(m)) } } },

        fn "pthread_condattr_init"(a: *mut c_long) -> c_int { if a.is_null() { libc::EINVAL } else { unsafe { *a = c_long::from(libc::CLOCK_REALTIME) }; 0 } },
        fn "pthread_condattr_setclock"(a: *mut c_long, clk: libc::clockid_t) -> c_int { if a.is_null() { libc::EINVAL } else { unsafe { *a = c_long::from(clk) }; 0 } },
        fn "pthread_cond_init"(c: *mut c_void, a: *const c_long) -> c_int {
            unsafe {
                CondBox::alloc_init(c, libc::EINVAL, |ptr| {
                    if a.is_null() {
                        libc::pthread_cond_init(ptr, ptr::null())
                    } else {
                        let mut ga = std::mem::zeroed::<libc::pthread_condattr_t>();
                        libc::pthread_condattr_init(&raw mut ga);
                        libc::pthread_condattr_setclock(&raw mut ga, (*a) as libc::clockid_t);
                        let r = libc::pthread_cond_init(ptr, &raw const ga);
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
            if c.is_null() || m.is_null() { libc::EINVAL } else { unsafe { libc::pthread_cond_timedwait(cond_ptr(c), mutex_ptr(m), ts) } }
        },

        fn "pthread_rwlock_init"(rw: *mut c_void, _a: *const c_void) -> c_int {
            unsafe { RwlockBox::alloc_init(rw, libc::EINVAL, |ptr| libc::pthread_rwlock_init(ptr, ptr::null())) }
        },
        fn "pthread_rwlock_destroy"(rw: *mut c_void) -> c_int { unsafe { RwlockBox::destroy(rw, libc::EINVAL, libc::pthread_rwlock_destroy) } },
        fn "pthread_rwlock_rdlock"(rw: *mut c_void) -> c_int { if rw.is_null() { libc::EINVAL } else { unsafe { libc::pthread_rwlock_rdlock(rwlock_ptr(rw)) } } },
        fn "pthread_rwlock_wrlock"(rw: *mut c_void) -> c_int { if rw.is_null() { libc::EINVAL } else { unsafe { libc::pthread_rwlock_wrlock(rwlock_ptr(rw)) } } },
        fn "pthread_rwlock_unlock"(rw: *mut c_void) -> c_int { if rw.is_null() { libc::EINVAL } else { unsafe { libc::pthread_rwlock_unlock(rwlock_ptr(rw)) } } },

        fn "pthread_attr_init"(a: *mut c_void) -> c_int { unsafe { AttrBox::alloc_init(a, libc::EINVAL, |ptr| libc::pthread_attr_init(ptr)) } },
        fn "pthread_attr_destroy"(a: *mut c_void) -> c_int { unsafe { AttrBox::destroy(a, libc::EINVAL, libc::pthread_attr_destroy) } },
        fn "pthread_attr_setdetachstate"(a: *mut c_void, s: c_int) -> c_int { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| libc::pthread_attr_setdetachstate(p, s)) } },
        fn "pthread_attr_setstacksize"(a: *mut c_void, sz: usize) -> c_int { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| libc::pthread_attr_setstacksize(p, sz.max(131_072))) } },
        fn "pthread_attr_setschedparam"(a: *mut c_void, sp: *const libc::sched_param) -> c_int { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| libc::pthread_attr_setschedparam(p, sp)) } },
        fn "pthread_attr_getstack"(a: *const c_void, addr: *mut *mut c_void, sz: *mut usize) -> c_int { unsafe { AttrBox::get(a).map_or(libc::EINVAL, |p| libc::pthread_attr_getstack(p, addr, sz)) } },
        fn "pthread_getattr_np"(th: libc::pthread_t, a: *mut c_void) -> c_int { unsafe { AttrBox::alloc_init(a, libc::EINVAL, |ptr| libc::pthread_getattr_np(th, ptr)) } },
        fn "pthread_create"(th: *mut libc::pthread_t, a: *const c_void, start: extern "C" fn(*mut c_void) -> *mut c_void, arg: *mut c_void) -> c_int {
            unsafe { libc::pthread_create(th, AttrBox::get(a).unwrap_or(ptr::null_mut()), start, arg) }
        },

        fn "sem_init"(sem: *mut c_void, pshared: c_int, val: c_uint) -> c_int { unsafe { SemBox::alloc_init(sem, -1, |ptr| libc::sem_init(ptr, pshared, val)) } },
        fn "sem_destroy"(sem: *mut c_void) -> c_int { unsafe { SemBox::destroy(sem, -1, libc::sem_destroy) } },
        fn "sem_wait"(sem: *mut c_void) -> c_int { unsafe { SemBox::get(sem).map_or(-1, |p| libc::sem_wait(p)) } },
        fn "sem_post"(sem: *mut c_void) -> c_int { unsafe { SemBox::get(sem).map_or(-1, |p| libc::sem_post(p)) } },
    }
}

#[cfg(test)]
mod tests {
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

            // verify PTHREAD_MUTEX_INITIALIZER lazy init without calling pthread_mutex_init first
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
}
