use std::ffi::c_int;
use std::ptr;

use crate::shims::SymTable;

pub(super) fn bionic_to_glibc_sigset(mask: u64) -> libc::sigset_t {
    const {
        assert!(size_of::<libc::sigset_t>() >= size_of::<u64>());
    }
    let mut out: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe {
        ptr::copy_nonoverlapping(mask.to_ne_bytes().as_ptr(), (&raw mut out).cast::<u8>(), 8);
    }
    out
}

pub(super) fn glibc_to_bionic_sigset(set: &libc::sigset_t) -> u64 {
    const {
        assert!(size_of::<libc::sigset_t>() >= size_of::<u64>());
    }
    let mut bytes = [0u8; 8];
    unsafe {
        ptr::copy_nonoverlapping(ptr::from_ref(set).cast::<u8>(), bytes.as_mut_ptr(), 8);
    }
    u64::from_ne_bytes(bytes)
}

#[repr(C)]
struct BionicSigaction {
    sa_flags: c_int,
    pad: c_int,
    sa_handler: usize,
    sa_mask: u64,
    sa_restorer: usize,
}

unsafe extern "C" fn bionic_sigaction(
    signum: c_int,
    act: *const BionicSigaction,
    oldact: *mut BionicSigaction,
) -> c_int {
    let mut g_act: libc::sigaction = unsafe { std::mem::zeroed() };
    let mut g_old: libc::sigaction = unsafe { std::mem::zeroed() };

    let act_ptr = if act.is_null() {
        ptr::null()
    } else {
        let a = unsafe { &*act };
        g_act.sa_sigaction = a.sa_handler;
        g_act.sa_flags = a.sa_flags;
        g_act.sa_restorer = if a.sa_restorer == 0 {
            None
        } else {
            Some(unsafe { std::mem::transmute::<usize, extern "C" fn()>(a.sa_restorer) })
        };
        g_act.sa_mask = bionic_to_glibc_sigset(a.sa_mask);
        &raw const g_act
    };

    let old_ptr = if oldact.is_null() {
        ptr::null_mut()
    } else {
        &raw mut g_old
    };

    let rc = unsafe { libc::sigaction(signum, act_ptr, old_ptr) };
    if rc == 0 && !oldact.is_null() {
        unsafe {
            (*oldact).sa_flags = g_old.sa_flags;
            (*oldact).pad = 0;
            (*oldact).sa_handler = g_old.sa_sigaction;
            (*oldact).sa_mask = glibc_to_bionic_sigset(&g_old.sa_mask);
            (*oldact).sa_restorer = g_old.sa_restorer.map_or(0, |f| f as usize);
        }
    }
    rc
}

pub(super) unsafe extern "C" fn bionic_sigemptyset(set: *mut u64) -> c_int {
    if set.is_null() {
        unsafe { *libc::__errno_location() = libc::EINVAL };
        -1
    } else {
        unsafe { *set = 0 };
        0
    }
}

pub(super) unsafe extern "C" fn bionic_sigfillset(set: *mut u64) -> c_int {
    if set.is_null() {
        unsafe { *libc::__errno_location() = libc::EINVAL };
        -1
    } else {
        unsafe { *set = !0u64 };
        0
    }
}

pub(super) unsafe extern "C" fn bionic_sigisemptyset(set: *const u64) -> c_int {
    if set.is_null() {
        unsafe { *libc::__errno_location() = libc::EINVAL };
        -1
    } else {
        i32::from(unsafe { *set } == 0)
    }
}

pub(super) unsafe extern "C" fn bionic_sigaddset(set: *mut u64, sig: c_int) -> c_int {
    if set.is_null() || !(1..=64).contains(&sig) {
        unsafe { *libc::__errno_location() = libc::EINVAL };
        return -1;
    }
    unsafe { *set |= 1u64 << (sig - 1) };
    0
}

pub(super) unsafe extern "C" fn bionic_sigdelset(set: *mut u64, sig: c_int) -> c_int {
    if set.is_null() || !(1..=64).contains(&sig) {
        unsafe { *libc::__errno_location() = libc::EINVAL };
        return -1;
    }
    unsafe { *set &= !(1u64 << (sig - 1)) };
    0
}

pub(super) unsafe extern "C" fn bionic_sigismember(set: *const u64, sig: c_int) -> c_int {
    if set.is_null() || !(1..=64).contains(&sig) {
        unsafe { *libc::__errno_location() = libc::EINVAL };
        return -1;
    }
    i32::from((unsafe { *set } & (1u64 << (sig - 1))) != 0)
}

pub(super) unsafe extern "C" fn bionic_sigprocmask(
    how: c_int,
    set: *const u64,
    oldset: *mut u64,
) -> c_int {
    let g_set = (!set.is_null()).then(|| bionic_to_glibc_sigset(unsafe { *set }));
    let mut g_old: libc::sigset_t = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::sigprocmask(
            how,
            g_set.as_ref().map_or(ptr::null(), ptr::from_ref),
            if oldset.is_null() {
                ptr::null_mut()
            } else {
                &raw mut g_old
            },
        )
    };
    if rc == 0 && !oldset.is_null() {
        unsafe { *oldset = glibc_to_bionic_sigset(&g_old) };
    }
    rc
}

pub(super) unsafe extern "C" fn bionic_pthread_sigmask(
    how: c_int,
    set: *const u64,
    oldset: *mut u64,
) -> c_int {
    let g_set = (!set.is_null()).then(|| bionic_to_glibc_sigset(unsafe { *set }));
    let mut g_old: libc::sigset_t = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::pthread_sigmask(
            how,
            g_set.as_ref().map_or(ptr::null(), ptr::from_ref),
            if oldset.is_null() {
                ptr::null_mut()
            } else {
                &raw mut g_old
            },
        )
    };
    if rc == 0 && !oldset.is_null() {
        unsafe { *oldset = glibc_to_bionic_sigset(&g_old) };
    }
    rc
}

pub(super) fn signal_shims() -> SymTable {
    shims! {
        // bionic lp64 uses 8-byte sigset_t / sigset64_t (glibc uses 128-byte)
        "sigemptyset" => bionic_sigemptyset,
        "sigemptyset64" => bionic_sigemptyset,
        "sigfillset" => bionic_sigfillset,
        "sigfillset64" => bionic_sigfillset,
        "sigisemptyset" => bionic_sigisemptyset,
        "sigisemptyset64" => bionic_sigisemptyset,
        "sigaddset" => bionic_sigaddset,
        "sigaddset64" => bionic_sigaddset,
        "sigdelset" => bionic_sigdelset,
        "sigdelset64" => bionic_sigdelset,
        "sigismember" => bionic_sigismember,
        "sigismember64" => bionic_sigismember,
        "sigprocmask" => bionic_sigprocmask,
        "sigprocmask64" => bionic_sigprocmask,
        "pthread_sigmask" => bionic_pthread_sigmask,
        "pthread_sigmask64" => bionic_pthread_sigmask,
        "sigaction" => bionic_sigaction,
        "sigaction64" => bionic_sigaction,
    }
}
