use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::locale::{LC_GLOBAL_LOCALE, bionic_strtold_l};
use super::setjmp::{bionic_longjmp, bionic_setjmp, bionic_sigsetjmp, bionic_underscore_setjmp};
use super::symbols;

pub(super) fn find_sym(name: &str) -> *mut c_void {
    symbols().into_iter().find(|(k, _)| *k == name).unwrap().1
}

pub(super) fn get_sigmask() -> u64 {
    let mut mask = 0u64;
    let rc = unsafe {
        libc::syscall(
            libc::SYS_rt_sigprocmask,
            libc::SIG_SETMASK,
            ptr::null::<u64>(),
            &raw mut mask,
            8usize,
        )
    };
    assert_eq!(rc, 0);
    mask
}

fn block_sigusr2(block: bool) {
    let bit = 1u64 << (libc::SIGUSR2 - 1);
    let how = if block {
        libc::SIG_BLOCK
    } else {
        libc::SIG_UNBLOCK
    };
    let rc = unsafe {
        libc::syscall(
            libc::SYS_rt_sigprocmask,
            how,
            &raw const bit,
            ptr::null_mut::<u64>(),
            8usize,
        )
    };
    assert_eq!(rc, 0);
}

#[test]
fn setjmp_and_sigsetjmp_restore_frame_and_sigmask() {
    static JUMPED: AtomicUsize = AtomicUsize::new(0);

    #[inline(never)]
    unsafe fn jump_out(env: *mut c_void, val: c_int) -> ! {
        unsafe { bionic_longjmp(env, val) }
    }

    // test on a dedicated thread so signal-mask mutations stay isolated
    std::thread::spawn(|| {
        let mut env = [0u64; 33];
        let env_ptr = env.as_mut_ptr().cast::<c_void>();
        let bit = 1u64 << (libc::SIGUSR2 - 1);

        // plain setjmp / longjmp saves and restores signal mask
        block_sigusr2(false);
        JUMPED.store(0, Ordering::SeqCst);
        let rc = unsafe { bionic_setjmp(env_ptr) };
        if rc == 0 {
            JUMPED.store(1, Ordering::SeqCst);
            block_sigusr2(true);
            unsafe { jump_out(env_ptr, 7) };
        }
        assert_eq!(rc, 7);
        assert_eq!(JUMPED.load(Ordering::SeqCst), 1);
        assert_eq!(get_sigmask() & bit, 0);

        // bionic _setjmp does not restore signal mask
        let rc = unsafe { bionic_underscore_setjmp(env_ptr) };
        if rc == 0 {
            block_sigusr2(true);
            unsafe { jump_out(env_ptr, 9) };
        }
        assert_eq!(rc, 9);
        assert_ne!(get_sigmask() & bit, 0);
        block_sigusr2(false);

        // sigsetjmp(env, 1) saves and restores signal mask
        block_sigusr2(false);
        let before = get_sigmask();
        assert_eq!(before & bit, 0);
        let rc = unsafe { bionic_sigsetjmp(env_ptr, 1) };
        if rc == 0 {
            block_sigusr2(true);
            assert_ne!(get_sigmask() & bit, 0);
            unsafe { jump_out(env_ptr, 11) };
        }
        assert_eq!(rc, 11);
        assert_eq!(get_sigmask() & bit, 0);

        // sigsetjmp(env, 0) preserves no-save behavior
        let rc = unsafe { bionic_sigsetjmp(env_ptr, 0) };
        if rc == 0 {
            block_sigusr2(true);
            unsafe { jump_out(env_ptr, 13) };
        }
        assert_eq!(rc, 13);
        assert_ne!(get_sigmask() & bit, 0);
        block_sigusr2(false);
    })
    .join()
    .unwrap();
}

#[test]
fn strtold_l_returns_native_long_double_abi() {
    let mut end = ptr::null_mut();
    let input = c"1.0xyz";
    #[cfg(target_arch = "x86_64")]
    {
        let xmm = unsafe { bionic_strtold_l(input.as_ptr(), &raw mut end, LC_GLOBAL_LOCALE) };
        let raw = unsafe { std::mem::transmute::<core::arch::x86_64::__m128i, u128>(xmm) };
        assert_eq!(raw, 0x3fff_0000_0000_0000_0000_0000_0000_0000u128);
        assert_eq!(unsafe { CStr::from_ptr(end) }, c"xyz");
    }
    #[cfg(target_arch = "aarch64")]
    {
        let mut raw = 0u128;
        unsafe {
            core::arch::asm!(
                "str {out}, [sp, #-16]!",
                "bl {func}",
                "ldr {out}, [sp], #16",
                "str q0, [{out}]",
                func = sym bionic_strtold_l,
                out = in(reg) &raw mut raw,
                in("x0") input.as_ptr(),
                in("x1") &raw mut end,
                in("x2") LC_GLOBAL_LOCALE,
                clobber_abi("C"),
            );
        }
        assert_eq!(raw, 0x3fff_0000_0000_0000_0000_0000_0000_0000u128);
        assert_eq!(unsafe { CStr::from_ptr(end) }, c"xyz");
    }
}

#[test]
fn cxa_thread_atexit_runs_destructor_on_thread_exit() {
    type RegFn = unsafe extern "C" fn(
        Option<unsafe extern "C" fn(*mut c_void)>,
        *mut c_void,
        *mut c_void,
    ) -> c_int;

    struct ThreadCtx {
        reg: RegFn,
        jit_dtor: unsafe extern "C" fn(*mut c_void),
        flag_ptr: *mut c_void,
        page: *mut c_void,
        posix_key: libc::pthread_key_t,
    }

    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static NESTED_CALLS: AtomicUsize = AtomicUsize::new(0);
    static SAW_POSIX_KEY: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn nested_dtor(obj: *mut c_void) {
        assert_eq!(obj as usize, 0x5678);
        NESTED_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    unsafe extern "C" fn dtor(obj: *mut c_void) {
        let ctx = unsafe { &*obj.cast::<ThreadCtx>() };
        if unsafe { libc::pthread_getspecific(ctx.posix_key) } as usize == 0xbeef {
            SAW_POSIX_KEY.fetch_add(1, Ordering::SeqCst);
        }
        assert_eq!(
            unsafe {
                (ctx.reg)(
                    Some(nested_dtor),
                    ptr::without_provenance_mut(0x5678),
                    ptr::null_mut(),
                )
            },
            0
        );
        CALLS.fetch_add(1, Ordering::SeqCst);
    }

    extern "C" fn thread_main(arg: *mut c_void) -> *mut c_void {
        let ctx = unsafe { &*arg.cast::<ThreadCtx>() };
        assert_eq!(
            unsafe { libc::pthread_setspecific(ctx.posix_key, ptr::without_provenance(0xbeef)) },
            0
        );
        assert_eq!(unsafe { (ctx.reg)(Some(dtor), arg, ptr::null_mut()) }, 0);
        assert_eq!(
            unsafe { (ctx.reg)(Some(ctx.jit_dtor), ctx.flag_ptr, ctx.page) },
            0
        );
        ptr::null_mut()
    }

    let reg: RegFn = unsafe { std::mem::transmute(find_sym("__cxa_thread_atexit_impl")) };

    // also test a destructor outside glibc's link_map on a fresh pthread_create thread
    #[cfg(target_arch = "x86_64")]
    let code: &[u8] = &[0xc7, 0x07, 0x01, 0x00, 0x00, 0x00, 0xc3]; // mov dword ptr [rdi], 1; ret
    #[cfg(target_arch = "aarch64")]
    let code: &[u8] = &[
        0x21, 0x00, 0x80, 0x52, // mov w1, #1
        0x01, 0x00, 0x00, 0xb9, // str w1, [x0]
        0xc0, 0x03, 0x5f, 0xd6, // ret
    ];
    let page = unsafe {
        libc::mmap(
            ptr::null_mut(),
            4096,
            libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    assert_ne!(page, libc::MAP_FAILED);
    unsafe { ptr::copy_nonoverlapping(code.as_ptr(), page.cast::<u8>(), code.len()) };
    let jit_dtor: unsafe extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(page) };
    let flag = std::sync::atomic::AtomicU32::new(0);

    let mut posix_key = 0;
    assert_eq!(
        unsafe { libc::pthread_key_create(&raw mut posix_key, None) },
        0
    );

    let mut ctx = ThreadCtx {
        reg,
        jit_dtor,
        flag_ptr: (&raw const flag).cast_mut().cast(),
        page,
        posix_key,
    };
    let mut tid: libc::pthread_t = 0;
    assert_eq!(
        unsafe {
            libc::pthread_create(
                &raw mut tid,
                ptr::null(),
                thread_main,
                (&raw mut ctx).cast(),
            )
        },
        0
    );
    assert_eq!(unsafe { libc::pthread_join(tid, ptr::null_mut()) }, 0);
    assert_eq!(unsafe { libc::pthread_key_delete(posix_key) }, 0);

    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    assert_eq!(NESTED_CALLS.load(Ordering::SeqCst), 1);
    assert_eq!(SAW_POSIX_KEY.load(Ordering::SeqCst), 1);
    assert_eq!(flag.load(Ordering::SeqCst), 1);
    unsafe { libc::munmap(page, 4096) };
}

#[test]
fn newlocale_returns_null_on_unsupported_locale() {
    let newloc: unsafe extern "C" fn(c_int, *const c_char, libc::locale_t) -> libc::locale_t =
        unsafe { std::mem::transmute(find_sym("newlocale")) };
    let freeloc: unsafe extern "C" fn(libc::locale_t) =
        unsafe { std::mem::transmute(find_sym("freelocale")) };

    let bad = unsafe {
        newloc(
            libc::LC_ALL_MASK,
            c"nonexistent_locale_zz_ZZ".as_ptr(),
            ptr::null_mut(),
        )
    };
    assert!(bad.is_null());

    let good = unsafe { newloc(libc::LC_ALL_MASK, c"C".as_ptr(), ptr::null_mut()) };
    assert!(!good.is_null());
    unsafe { freeloc(good) };
}
