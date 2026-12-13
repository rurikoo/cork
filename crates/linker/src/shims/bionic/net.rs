use std::ffi::{c_char, c_int, c_void};
use std::ptr;

use crate::shims::SymTable;

#[repr(C)]
pub(super) struct RawAddrinfo {
    pub(super) ai_flags: c_int,
    pub(super) ai_family: c_int,
    pub(super) ai_socktype: c_int,
    ai_protocol: c_int,
    ai_addrlen: libc::socklen_t,
    _pad: u32,
    ptr1: *mut c_void,            // glibc: ai_addr      / bionic: ai_canonname
    pub(super) ptr2: *mut c_void, // glibc: ai_canonname / bionic: ai_addr
    ai_next: *mut RawAddrinfo,
}

unsafe fn swap_addrinfo_list(mut head: *mut RawAddrinfo) {
    while !head.is_null() {
        unsafe {
            std::mem::swap(&mut (*head).ptr1, &mut (*head).ptr2);
            head = (*head).ai_next;
        }
    }
}

const BIONIC_AI_PASSIVE: c_int = 0x0001;
const BIONIC_AI_CANONNAME: c_int = 0x0002;
pub(super) const BIONIC_AI_NUMERICHOST: c_int = 0x0004;
pub(super) const BIONIC_AI_NUMERICSERV: c_int = 0x0008;
const BIONIC_AI_ALL: c_int = 0x0100;
const BIONIC_AI_V4MAPPED_CFG: c_int = 0x0200;
pub(super) const BIONIC_AI_ADDRCONFIG: c_int = 0x0400;
const BIONIC_AI_V4MAPPED: c_int = 0x0800;
const BIONIC_AI_KNOWN: c_int = BIONIC_AI_PASSIVE
    | BIONIC_AI_CANONNAME
    | BIONIC_AI_NUMERICHOST
    | BIONIC_AI_NUMERICSERV
    | BIONIC_AI_ALL
    | BIONIC_AI_V4MAPPED_CFG
    | BIONIC_AI_ADDRCONFIG
    | BIONIC_AI_V4MAPPED;

const BIONIC_EAI_ADDRFAMILY: c_int = 1;
pub(super) const BIONIC_EAI_AGAIN: c_int = 2;
pub(super) const BIONIC_EAI_BADFLAGS: c_int = 3;
const BIONIC_EAI_FAIL: c_int = 4;
const BIONIC_EAI_FAMILY: c_int = 5;
const BIONIC_EAI_MEMORY: c_int = 6;
const BIONIC_EAI_NODATA: c_int = 7;
pub(super) const BIONIC_EAI_NONAME: c_int = 8;
const BIONIC_EAI_SERVICE: c_int = 9;
const BIONIC_EAI_SOCKTYPE: c_int = 10;
const BIONIC_EAI_SYSTEM: c_int = 11;
const BIONIC_EAI_OVERFLOW: c_int = 14;
const GLIBC_EAI_ADDRFAMILY: c_int = -9;

pub(super) fn bionic_ai_flags_to_glibc(flags: c_int) -> Result<c_int, c_int> {
    if (flags & !BIONIC_AI_KNOWN) != 0 {
        return Err(BIONIC_EAI_BADFLAGS);
    }
    let mut out = 0;
    for (bionic, glibc) in [
        (BIONIC_AI_PASSIVE, libc::AI_PASSIVE),
        (BIONIC_AI_CANONNAME, libc::AI_CANONNAME),
        (BIONIC_AI_NUMERICHOST, libc::AI_NUMERICHOST),
        (BIONIC_AI_NUMERICSERV, libc::AI_NUMERICSERV),
        (BIONIC_AI_ALL, libc::AI_ALL),
        (BIONIC_AI_V4MAPPED_CFG, libc::AI_V4MAPPED),
        (BIONIC_AI_ADDRCONFIG, libc::AI_ADDRCONFIG),
        (BIONIC_AI_V4MAPPED, libc::AI_V4MAPPED),
    ] {
        if (flags & bionic) != 0 {
            out |= glibc;
        }
    }
    Ok(out)
}

pub(super) fn glibc_eai_to_bionic(err: c_int) -> c_int {
    match err {
        0 => 0,
        libc::EAI_BADFLAGS => BIONIC_EAI_BADFLAGS,
        libc::EAI_NONAME => BIONIC_EAI_NONAME,
        libc::EAI_AGAIN => BIONIC_EAI_AGAIN,
        libc::EAI_NODATA => BIONIC_EAI_NODATA,
        libc::EAI_FAMILY => BIONIC_EAI_FAMILY,
        libc::EAI_SOCKTYPE => BIONIC_EAI_SOCKTYPE,
        libc::EAI_SERVICE => BIONIC_EAI_SERVICE,
        GLIBC_EAI_ADDRFAMILY => BIONIC_EAI_ADDRFAMILY,
        libc::EAI_MEMORY => BIONIC_EAI_MEMORY,
        libc::EAI_SYSTEM => BIONIC_EAI_SYSTEM,
        libc::EAI_OVERFLOW => BIONIC_EAI_OVERFLOW,
        _ => BIONIC_EAI_FAIL,
    }
}

fn bionic_eai_to_glibc(err: c_int) -> c_int {
    match err {
        0 => 0,
        BIONIC_EAI_ADDRFAMILY => GLIBC_EAI_ADDRFAMILY,
        BIONIC_EAI_AGAIN => libc::EAI_AGAIN,
        BIONIC_EAI_BADFLAGS => libc::EAI_BADFLAGS,
        BIONIC_EAI_FAIL => libc::EAI_FAIL,
        BIONIC_EAI_FAMILY => libc::EAI_FAMILY,
        BIONIC_EAI_MEMORY => libc::EAI_MEMORY,
        BIONIC_EAI_NODATA => libc::EAI_NODATA,
        BIONIC_EAI_NONAME => libc::EAI_NONAME,
        BIONIC_EAI_SERVICE => libc::EAI_SERVICE,
        BIONIC_EAI_SOCKTYPE => libc::EAI_SOCKTYPE,
        BIONIC_EAI_SYSTEM => libc::EAI_SYSTEM,
        BIONIC_EAI_OVERFLOW => libc::EAI_OVERFLOW,
        _ => c_int::MIN,
    }
}

pub(super) unsafe extern "C" fn bionic_getaddrinfo(
    node: *const c_char,
    service: *const c_char,
    hints: *const RawAddrinfo,
    res: *mut *mut RawAddrinfo,
) -> c_int {
    let mut g_hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    let hints_ptr = if hints.is_null() {
        ptr::null()
    } else {
        let h = unsafe { &*hints };
        let Ok(flags) = bionic_ai_flags_to_glibc(h.ai_flags) else {
            return BIONIC_EAI_BADFLAGS;
        };
        g_hints.ai_flags = flags;
        g_hints.ai_family = h.ai_family;
        g_hints.ai_socktype = h.ai_socktype;
        g_hints.ai_protocol = h.ai_protocol;
        g_hints.ai_addrlen = h.ai_addrlen;
        &raw const g_hints
    };
    let rc = unsafe { libc::getaddrinfo(node, service, hints_ptr, res.cast()) };
    if rc == 0 && !res.is_null() {
        unsafe { swap_addrinfo_list(*res) };
    }
    glibc_eai_to_bionic(rc)
}

pub(super) unsafe extern "C" fn bionic_gai_strerror(err: c_int) -> *const c_char {
    unsafe { libc::gai_strerror(bionic_eai_to_glibc(err)) }
}

pub(super) fn net_shims() -> SymTable {
    shims! {
        "getaddrinfo" => bionic_getaddrinfo,
        "gai_strerror" => bionic_gai_strerror,
        fn "freeaddrinfo"(res: *mut RawAddrinfo) {
            if !res.is_null() {
                unsafe {
                    swap_addrinfo_list(res);
                    libc::freeaddrinfo(res.cast());
                }
            }
        },
    }
}
