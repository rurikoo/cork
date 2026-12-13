use std::ffi::{CStr, c_char, c_int};
use std::ptr;

use super::net::{
    BIONIC_AI_ADDRCONFIG, BIONIC_AI_NUMERICHOST, BIONIC_AI_NUMERICSERV, BIONIC_EAI_AGAIN,
    BIONIC_EAI_BADFLAGS, BIONIC_EAI_NONAME, RawAddrinfo, bionic_ai_flags_to_glibc,
    bionic_gai_strerror, bionic_getaddrinfo, glibc_eai_to_bionic,
};
use super::signal::{
    bionic_pthread_sigmask, bionic_sigaddset, bionic_sigdelset, bionic_sigemptyset,
    bionic_sigfillset, bionic_sigisemptyset, bionic_sigismember, bionic_sigprocmask,
};
use super::tests::{find_sym, get_sigmask};
use super::{PROP_VALUE_MAX, bionic_system_property_get, set_abi};

#[test]
fn getaddrinfo_translates_bionic_flags_and_eai_codes() {
    assert_eq!(
        bionic_ai_flags_to_glibc(BIONIC_AI_ADDRCONFIG | BIONIC_AI_NUMERICSERV),
        Ok(libc::AI_ADDRCONFIG | libc::AI_NUMERICSERV)
    );
    assert_eq!(bionic_ai_flags_to_glibc(1 << 20), Err(BIONIC_EAI_BADFLAGS));
    assert_eq!(glibc_eai_to_bionic(libc::EAI_NONAME), BIONIC_EAI_NONAME);
    assert_eq!(glibc_eai_to_bionic(libc::EAI_AGAIN), BIONIC_EAI_AGAIN);

    let mut hints: RawAddrinfo = unsafe { std::mem::zeroed() };
    hints.ai_flags = BIONIC_AI_NUMERICHOST | BIONIC_AI_NUMERICSERV;
    hints.ai_family = libc::AF_INET;
    hints.ai_socktype = libc::SOCK_STREAM;
    let mut res: *mut RawAddrinfo = ptr::null_mut();
    let rc = unsafe {
        bionic_getaddrinfo(
            c"127.0.0.1".as_ptr(),
            c"80".as_ptr(),
            &raw const hints,
            &raw mut res,
        )
    };
    assert_eq!(rc, 0);
    assert!(!res.is_null());
    unsafe {
        // bionic layout puts ai_addr in ptr2
        assert!(!(*res).ptr2.is_null());
        let free: unsafe extern "C" fn(*mut RawAddrinfo) =
            std::mem::transmute(find_sym("freeaddrinfo"));
        free(res);
    }

    hints.ai_flags = 1 << 20;
    let rc = unsafe {
        bionic_getaddrinfo(
            c"127.0.0.1".as_ptr(),
            c"80".as_ptr(),
            &raw const hints,
            &raw mut res,
        )
    };
    assert_eq!(rc, BIONIC_EAI_BADFLAGS);

    let msg = unsafe { CStr::from_ptr(bionic_gai_strerror(BIONIC_EAI_BADFLAGS)) };
    assert!(!msg.to_bytes().is_empty());
}

#[test]
fn strerror_r_uses_xsi_abi() {
    let strerror_r_fn: unsafe extern "C" fn(c_int, *mut c_char, usize) -> c_int =
        unsafe { std::mem::transmute(find_sym("strerror_r")) };
    let mut buf = [0 as c_char; 64];
    assert_eq!(
        unsafe { strerror_r_fn(libc::EINVAL, buf.as_mut_ptr(), buf.len()) },
        0
    );
    assert!(
        !unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_bytes()
            .is_empty()
    );
}

#[test]
fn sigset_and_64_shims_operate_on_8_byte_sets() {
    let mut set = 0u64;
    assert_eq!(unsafe { bionic_sigemptyset(&raw mut set) }, 0);
    assert_eq!(unsafe { bionic_sigisemptyset(&raw const set) }, 1);
    assert_eq!(unsafe { bionic_sigaddset(&raw mut set, libc::SIGUSR1) }, 0);
    assert_eq!(unsafe { bionic_sigisemptyset(&raw const set) }, 0);
    assert_eq!(
        unsafe { bionic_sigismember(&raw const set, libc::SIGUSR1) },
        1
    );
    assert_eq!(unsafe { bionic_sigdelset(&raw mut set, libc::SIGUSR1) }, 0);
    assert_eq!(unsafe { bionic_sigisemptyset(&raw const set) }, 1);
    assert_eq!(unsafe { bionic_sigaddset(&raw mut set, 65) }, -1);
    assert!(!find_sym("sigisemptyset64").is_null());
    assert!(!find_sym("sigprocmask64").is_null());
    assert!(!find_sym("pthread_sigmask64").is_null());
}

#[test]
fn sigprocmask_and_pthread_sigmask_keep_glibc_internal_signals_unblocked() {
    std::thread::spawn(|| {
        let mut full = 0u64;
        let mut prev = 0u64;
        let glibc_internal = (1u64 << 31) | (1u64 << 32); // signals 32 (sigcancel) and 33 (sigsetxid)
        let usr2_bit = 1u64 << (libc::SIGUSR2 - 1);

        assert_eq!(unsafe { bionic_sigfillset(&raw mut full) }, 0);
        assert_eq!(
            unsafe { bionic_sigprocmask(libc::SIG_SETMASK, &raw const full, &raw mut prev) },
            0
        );
        let mask = get_sigmask();
        assert_eq!(mask & glibc_internal, 0);
        assert_ne!(mask & usr2_bit, 0);
        assert_eq!(
            unsafe { bionic_sigprocmask(libc::SIG_SETMASK, &raw const prev, ptr::null_mut()) },
            0
        );

        assert_eq!(
            unsafe { bionic_pthread_sigmask(libc::SIG_SETMASK, &raw const full, &raw mut prev) },
            0
        );
        let mask = get_sigmask();
        assert_eq!(mask & glibc_internal, 0);
        assert_ne!(mask & usr2_bit, 0);
        assert_eq!(
            unsafe { bionic_pthread_sigmask(libc::SIG_SETMASK, &raw const prev, ptr::null_mut()) },
            0
        );
    })
    .join()
    .unwrap();
}

#[test]
fn system_property_get_reflects_configured_abi() {
    set_abi("x86_64".to_string());
    let mut buf = [0 as c_char; PROP_VALUE_MAX];
    let len =
        unsafe { bionic_system_property_get(c"ro.product.cpu.abi".as_ptr(), buf.as_mut_ptr()) };
    assert_eq!(len, 6);
    assert_eq!(unsafe { CStr::from_ptr(buf.as_ptr()) }, c"x86_64");
}
