use std::ffi::{c_int, c_long, c_void};
use std::marker::PhantomData;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

const MAGIC_MUTEX: u32 = 0x4d54_5831;
const MAGIC_COND: u32 = 0x434e_4431;
const MAGIC_RWLOCK: u32 = 0x5257_4c31;
const MAGIC_ATTR: u32 = 0x4154_5231;
const MAGIC_SEM: u32 = 0x5345_4d31;

static PTHREAD_LAZY_INIT_LOCK: Mutex<()> = Mutex::new(());

/// matches bionic's 4-byte `int32_t __private[]` alignment;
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

pub(super) struct Boxed<T, const MAGIC: u32>(PhantomData<T>);

impl<T, const MAGIC: u32> Boxed<T, MAGIC> {
    pub(super) unsafe fn get(bionic: *const c_void) -> Option<*mut T> {
        if bionic.is_null() {
            return None;
        }
        let slot = unsafe { &*bionic.cast::<BionicSlot>() };
        slot.load_ptr(MAGIC).map(|addr| addr as *mut T)
    }

    pub(super) unsafe fn alloc_init(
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

    pub(super) unsafe fn get_or_init(
        bionic: *mut c_void,
        init: impl FnOnce(u32, *mut T),
    ) -> *mut T {
        let slot = unsafe { &*bionic.cast::<BionicSlot>() };
        if let Some(addr) = slot.load_ptr(MAGIC) {
            return addr as *mut T;
        }
        let _guard = PTHREAD_LAZY_INIT_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(addr) = slot.load_ptr(MAGIC) {
            return addr as *mut T;
        }
        let init_word = slot.init_word.load(Ordering::Relaxed);
        let boxed = Box::into_raw(Box::new(unsafe { std::mem::zeroed::<T>() }));
        init(init_word, boxed);
        slot.store_ptr(boxed as usize, MAGIC);
        boxed
    }

    pub(super) unsafe fn destroy(
        bionic: *mut c_void,
        null_err: c_int,
        f: unsafe extern "C" fn(*mut T) -> c_int,
    ) -> c_int {
        if bionic.is_null() {
            return null_err;
        }
        let _guard = PTHREAD_LAZY_INIT_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let slot = unsafe { &*bionic.cast::<BionicSlot>() };
        if let Some(addr) = slot.load_ptr(MAGIC) {
            let ptr = addr as *mut T;
            let rc = unsafe { f(ptr) };
            if rc == 0 {
                let _ = slot.take_ptr(MAGIC);
                drop(unsafe { Box::from_raw(ptr) });
            }
            return rc;
        }
        0
    }
}

pub(super) type MutexBox = Boxed<libc::pthread_mutex_t, MAGIC_MUTEX>;
pub(super) type CondBox = Boxed<libc::pthread_cond_t, MAGIC_COND>;
pub(super) type RwlockBox = Boxed<libc::pthread_rwlock_t, MAGIC_RWLOCK>;
pub(super) type AttrBox = Boxed<libc::pthread_attr_t, MAGIC_ATTR>;
pub(super) type SemBox = Boxed<libc::sem_t, MAGIC_SEM>;

pub(super) fn bionic_mutex_kind(raw: c_long) -> c_int {
    match raw & 3 {
        1 => libc::PTHREAD_MUTEX_RECURSIVE,
        2 => libc::PTHREAD_MUTEX_ERRORCHECK,
        _ => libc::PTHREAD_MUTEX_NORMAL,
    }
}

pub(super) unsafe fn init_glibc_mutex(m: *mut libc::pthread_mutex_t, kind: c_int) -> c_int {
    unsafe {
        let mut attr = std::mem::zeroed::<libc::pthread_mutexattr_t>();
        libc::pthread_mutexattr_init(&raw mut attr);
        libc::pthread_mutexattr_settype(&raw mut attr, kind);
        let rc = libc::pthread_mutex_init(m, &raw const attr);
        libc::pthread_mutexattr_destroy(&raw mut attr);
        rc
    }
}

pub(super) unsafe fn mutex_ptr(m: *mut c_void) -> *mut libc::pthread_mutex_t {
    unsafe {
        MutexBox::get_or_init(m, |init_word, ptr| {
            let _ = init_glibc_mutex(ptr, bionic_mutex_kind(c_long::from(init_word >> 14)));
        })
    }
}

pub(super) unsafe fn cond_ptr(c: *mut c_void) -> *mut libc::pthread_cond_t {
    unsafe {
        CondBox::get_or_init(c, |_, ptr| {
            libc::pthread_cond_init(ptr, ptr::null());
        })
    }
}

pub(super) unsafe fn rwlock_ptr(rw: *mut c_void) -> *mut libc::pthread_rwlock_t {
    unsafe {
        RwlockBox::get_or_init(rw, |_, ptr| {
            libc::pthread_rwlock_init(ptr, ptr::null());
        })
    }
}
