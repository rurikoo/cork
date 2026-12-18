use std::ffi::{c_int, c_void};
use std::ptr;

use super::signal::{bionic_to_glibc_sigset, glibc_to_bionic_sigset};
use crate::shims::SymTable;

const SIGMASK_SAVED_MAGIC: u64 = 0x5349_474d_4153_4b31;

// glibc _setjmp only writes __jmpbuf + __mask_was_saved (0..68 on x86_64, 0..180 on aarch64),
// leaving 16 bytes inside bionic's jmp_buf tail for saved-mask magic and 8-byte kernel sigset
#[cfg(target_arch = "x86_64")]
const SIGMASK_FLAG_OFFSET: usize = 0x48;
#[cfg(target_arch = "aarch64")]
const SIGMASK_FLAG_OFFSET: usize = 0xb8;
const SIGMASK_VAL_OFFSET: usize = SIGMASK_FLAG_OFFSET + 8;

unsafe extern "C" {
    fn _setjmp(env: *mut c_void) -> c_int;
    fn _longjmp(env: *mut c_void, val: c_int) -> !;
}

unsafe extern "C" fn bionic_sigsetjmp_prepare(env: *mut u8, savemask: c_int) {
    unsafe {
        let flag = env.add(SIGMASK_FLAG_OFFSET);
        if savemask != 0 {
            let mut g_old: libc::sigset_t = std::mem::zeroed();
            if libc::pthread_sigmask(libc::SIG_SETMASK, ptr::null(), &raw mut g_old) == 0 {
                let mask = glibc_to_bionic_sigset(&g_old);
                ptr::copy_nonoverlapping(
                    mask.to_ne_bytes().as_ptr(),
                    env.add(SIGMASK_VAL_OFFSET),
                    8,
                );
                ptr::copy_nonoverlapping(SIGMASK_SAVED_MAGIC.to_ne_bytes().as_ptr(), flag, 8);
                return;
            }
        }
        ptr::copy_nonoverlapping(0u64.to_ne_bytes().as_ptr(), flag, 8);
    }
}

#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub(super) unsafe extern "C" fn bionic_sigsetjmp(_env: *mut c_void, _savemask: c_int) -> c_int {
    core::arch::naked_asm!(
        "push rdi",
        "call {prepare}",
        "pop rdi",
        "jmp {setjmp}@PLT",
        prepare = sym bionic_sigsetjmp_prepare,
        setjmp = sym _setjmp,
    );
}

#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
pub(super) unsafe extern "C" fn bionic_sigsetjmp(_env: *mut c_void, _savemask: c_int) -> c_int {
    core::arch::naked_asm!(
        "stp x0, x30, [sp, #-16]!",
        "bl {prepare}",
        "ldp x0, x30, [sp], #16",
        "b {setjmp}",
        prepare = sym bionic_sigsetjmp_prepare,
        setjmp = sym _setjmp,
    );
}

#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub(super) unsafe extern "C" fn bionic_setjmp(_env: *mut c_void) -> c_int {
    core::arch::naked_asm!(
        "mov esi, 1",
        "jmp {sigsetjmp}",
        sigsetjmp = sym bionic_sigsetjmp,
    );
}

#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
pub(super) unsafe extern "C" fn bionic_setjmp(_env: *mut c_void) -> c_int {
    core::arch::naked_asm!(
        "mov w1, #1",
        "b {sigsetjmp}",
        sigsetjmp = sym bionic_sigsetjmp,
    );
}

#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub(super) unsafe extern "C" fn bionic_underscore_setjmp(_env: *mut c_void) -> c_int {
    core::arch::naked_asm!(
        "xor esi, esi",
        "jmp {sigsetjmp}",
        sigsetjmp = sym bionic_sigsetjmp,
    );
}

#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
pub(super) unsafe extern "C" fn bionic_underscore_setjmp(_env: *mut c_void) -> c_int {
    core::arch::naked_asm!(
        "mov w1, #0",
        "b {sigsetjmp}",
        sigsetjmp = sym bionic_sigsetjmp,
    );
}

pub(super) unsafe extern "C" fn bionic_longjmp(env: *mut c_void, val: c_int) -> ! {
    unsafe {
        let base = env.cast::<u8>();
        let mut flag_bytes = [0u8; 8];
        ptr::copy_nonoverlapping(base.add(SIGMASK_FLAG_OFFSET), flag_bytes.as_mut_ptr(), 8);
        if u64::from_ne_bytes(flag_bytes) == SIGMASK_SAVED_MAGIC {
            let mut mask_bytes = [0u8; 8];
            ptr::copy_nonoverlapping(base.add(SIGMASK_VAL_OFFSET), mask_bytes.as_mut_ptr(), 8);
            let g_set = bionic_to_glibc_sigset(u64::from_ne_bytes(mask_bytes));
            libc::pthread_sigmask(libc::SIG_SETMASK, &raw const g_set, ptr::null_mut());
        }
        _longjmp(env, val)
    }
}

pub(super) fn setjmp_shims() -> SymTable {
    shims! {
        "setjmp" => bionic_setjmp,
        "_setjmp" => bionic_underscore_setjmp,
        "sigsetjmp" => bionic_sigsetjmp,
        "longjmp" => bionic_longjmp,
        "siglongjmp" => bionic_longjmp,
    }
}
