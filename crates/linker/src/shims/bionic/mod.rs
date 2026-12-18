mod locale;
mod net;
mod setjmp;
mod signal;
mod stdio;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_net_sig;

use std::borrow::Cow;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;
use std::sync::{OnceLock, RwLock};

use super::SymTable;

const PROP_VALUE_MAX: usize = 92;

static ACTIVE_ABI: OnceLock<RwLock<String>> = OnceLock::new();

fn default_abi() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        "arm64-v8a"
    }
}

pub fn set_abi(abi: String) {
    let lock = ACTIVE_ABI.get_or_init(|| RwLock::new(default_abi().to_string()));
    if let Ok(mut guard) = lock.write() {
        *guard = abi;
    }
}

fn current_abi() -> String {
    ACTIVE_ABI
        .get()
        .and_then(|l| l.read().ok().map(|g| g.clone()))
        .unwrap_or_else(|| default_abi().to_string())
}

static BIONIC_STACK_CHK_GUARD: usize = 0x595e_9fbd_94fd_a766;
static HOST_DSO_ANCHOR: u8 = 0;

unsafe extern "C" {
    fn __cxa_thread_atexit_impl(
        dtor: unsafe extern "C" fn(*mut c_void),
        obj: *mut c_void,
        dso_handle: *mut c_void,
    ) -> c_int;
}

unsafe extern "C" fn bionic_assert2(
    file: *const c_char,
    line: c_int,
    func: *const c_char,
    expr: *const c_char,
) {
    let f = if file.is_null() { c"".as_ptr() } else { file };
    let fnc = if func.is_null() { c"".as_ptr() } else { func };
    let e = if expr.is_null() { c"".as_ptr() } else { expr };
    unsafe {
        libc::fprintf(
            stdio::stderr,
            c"Assertion failed: %s (%s:%d: %s)\n".as_ptr(),
            e,
            f,
            line,
            fnc,
        );
        libc::abort();
    }
}

unsafe extern "C" fn bionic_system_property_get(name: *const c_char, value: *mut c_char) -> c_int {
    if value.is_null() {
        return 0;
    }
    let prop = if name.is_null() {
        ""
    } else {
        unsafe { CStr::from_ptr(name) }.to_str().unwrap_or("")
    };
    let val: Cow<'_, str> = match prop {
        "ro.build.version.sdk" => Cow::Borrowed("35"),
        "ro.build.version.release" => Cow::Borrowed("15"),
        "ro.product.model" => Cow::Borrowed("Pixel 9a"),
        "ro.product.manufacturer" => Cow::Borrowed("Google"),
        "ro.product.brand" => Cow::Borrowed("google"),
        "ro.product.device" | "ro.product.name" | "ro.hardware" => Cow::Borrowed("tegu"),
        "ro.product.cpu.abi" | "ro.product.cpu.abilist" | "ro.product.cpu.abilist64" => {
            Cow::Owned(current_abi())
        }
        "ro.build.characteristics" => Cow::Borrowed("default"),
        "persist.sys.locale" | "ro.product.locale" => Cow::Borrowed("en-US"),
        _ => Cow::Borrowed(""),
    };
    let bytes = val.as_bytes();
    let len = bytes.len().min(PROP_VALUE_MAX - 1);
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), value.cast::<u8>(), len);
        *value.add(len) = 0;
    }
    len as c_int
}

#[repr(C)]
struct BionicMallinfo {
    fields: [usize; 10],
}

pub fn symbols() -> SymTable {
    shims! {
        extend stdio::stdio_shims(),
        data "__stack_chk_guard" => (&raw const BIONIC_STACK_CHK_GUARD).cast_mut(),
        fn "__errno"() -> *mut c_int { unsafe { libc::__errno_location() } },
        fn "__assert"(f: *const c_char, line: c_int, expr: *const c_char) { unsafe { bionic_assert2(f, line, c"".as_ptr(), expr) }; },
        "__assert2" => bionic_assert2,
        fn "android_set_abort_message"(msg: *const c_char) {
            let m = if msg.is_null() { c"".as_ptr() } else { msg };
            unsafe { libc::fprintf(stdio::stderr, c"Abort message: %s\n".as_ptr(), m); }
        },
        "__system_property_get" => bionic_system_property_get,
        "sysconf" => super::sysconf::bionic_sysconf,
        fn "__fread_chk"(buf: *mut c_void, sz: usize, n: usize, s: *mut c_void, _chk: usize) -> usize { unsafe { libc::fread(buf, sz, n, stdio::unwrap_file(s)) } },
        fn "__fwrite_chk"(p: *const c_void, sz: usize, n: usize, s: *mut c_void, _chk: usize) -> usize { unsafe { libc::fwrite(p, sz, n, stdio::unwrap_file(s)) } },
        fn "__write_chk"(fd: c_int, buf: *const c_void, n: usize, _chk: usize) -> isize { unsafe { libc::write(fd, buf, n) } },
        fn "__strlen_chk"(s: *const c_char, _chk: usize) -> usize { unsafe { libc::strlen(s) } },
        fn "__strchr_chk"(s: *const c_char, c: c_int, _chk: usize) -> *mut c_char { unsafe { libc::strchr(s, c) } },
        fn "__strncpy_chk2"(d: *mut c_char, s: *const c_char, n: usize, _c1: usize, _c2: usize) -> *mut c_char { unsafe { libc::strncpy(d, s, n) } },
        fn "__umask_chk"(m: libc::mode_t) -> libc::mode_t { unsafe { libc::umask(m) } },
        fn "__FD_CLR_chk"(fd: c_int, set: *mut libc::fd_set, _chk: usize) { unsafe { libc::FD_CLR(fd, set) }; },
        fn "__FD_ISSET_chk"(fd: c_int, set: *mut libc::fd_set, _chk: usize) -> c_int { i32::from(unsafe { libc::FD_ISSET(fd, set) }) },
        fn "__FD_SET_chk"(fd: c_int, set: *mut libc::fd_set, _chk: usize) { unsafe { libc::FD_SET(fd, set) }; },
        fn "__sendto_chk"(fd: c_int, b: *const c_void, l: usize, _bl: usize, f: c_int, to: *const libc::sockaddr, tl: libc::socklen_t) -> isize { unsafe { libc::sendto(fd, b, l, f, to, tl) } },
        fn "strerror_r"(e: c_int, buf: *mut c_char, len: usize) -> c_int {
            if buf.is_null() {
                return libc::EINVAL;
            }
            unsafe { libc::strerror_r(e, buf, len) }
        },
        fn "__gnu_strerror_r"(e: c_int, buf: *mut c_char, len: usize) -> *mut c_char {
            if !buf.is_null() && len > 0 {
                unsafe { libc::strerror_r(e, buf, len) };
            }
            buf
        },
        extend signal::signal_shims(),
        extend net::net_shims(),
        extend setjmp::setjmp_shims(),
        fn "mallinfo"() -> BionicMallinfo { BionicMallinfo { fields: [0; 10] } },
        extend locale::locale_table(),
        fn "__cxa_thread_atexit_impl"(
            dtor: Option<unsafe extern "C" fn(*mut c_void)>,
            obj: *mut c_void,
            _dso: *mut c_void,
        ) -> c_int {
            let Some(dtor) = dtor else {
                return -1;
            };
            // pass a non-null host symbol so glibc initializes its per-thread link_map cache
            // on fresh pthread_create threads while still running in the c++ tls exit phase
            unsafe {
                __cxa_thread_atexit_impl(dtor, obj, (&raw const HOST_DSO_ANCHOR).cast_mut().cast())
            }
        },
        stub zero => [
            "__cxa_atexit", "__cxa_finalize", "__register_atfork",
            "__gcov_dump", "__gcov_flush", "pthread_atfork", "__libc_init",
            "ZSTD_trace_compress_begin", "ZSTD_trace_compress_end",
            "ZSTD_trace_decompress_begin", "ZSTD_trace_decompress_end",
        ],
    }
}
