use std::ffi::{CStr, VaList, c_char, c_double, c_int, c_long, c_uint, c_void};
use std::ptr;
use std::sync::OnceLock;

use super::SymTable;

static mut BIONIC_SF: [[u8; 152]; 3] = [[0; 152]; 3];
static BIONIC_STACK_CHK_GUARD: usize = 0x595e_9fbd_94fd_a766;
const LC_GLOBAL_LOCALE: libc::locale_t = ptr::without_provenance_mut(usize::MAX);

unsafe extern "C" {
    static mut stdin: *mut libc::FILE;
    static mut stdout: *mut libc::FILE;
    static mut stderr: *mut libc::FILE;
    fn vfprintf(stream: *mut libc::FILE, fmt: *const c_char, ap: VaList) -> c_int;
    fn vfscanf(stream: *mut libc::FILE, fmt: *const c_char, ap: VaList) -> c_int;
    fn fputwc(wc: libc::wchar_t, stream: *mut libc::FILE) -> c_uint;
    fn getwc(stream: *mut libc::FILE) -> c_uint;
    fn ungetwc(wc: c_uint, stream: *mut libc::FILE) -> c_uint;
    fn getc(stream: *mut libc::FILE) -> c_int;
    fn _setjmp(env: *mut c_void) -> c_int;
    fn _longjmp(env: *mut c_void, val: c_int) -> !;
}

unsafe fn unwrap_file(s: *mut c_void) -> *mut libc::FILE {
    let p = s as usize;
    let base = (&raw const BIONIC_SF) as usize;
    if p == base {
        unsafe { stdin }
    } else if p == base + 152 {
        unsafe { stdout }
    } else if p == base + 304 {
        unsafe { stderr }
    } else {
        s.cast()
    }
}

unsafe extern "C" fn bionic_fprintf(stream: *mut c_void, fmt: *const c_char, ap: ...) -> c_int {
    unsafe { vfprintf(unwrap_file(stream), fmt, ap) }
}

unsafe extern "C" fn bionic_vfprintf(stream: *mut c_void, fmt: *const c_char, ap: VaList) -> c_int {
    unsafe { vfprintf(unwrap_file(stream), fmt, ap) }
}

unsafe extern "C" fn bionic_fscanf(stream: *mut c_void, fmt: *const c_char, ap: ...) -> c_int {
    unsafe { vfscanf(unwrap_file(stream), fmt, ap) }
}

fn c_locale() -> libc::locale_t {
    static C_LOC: OnceLock<usize> = OnceLock::new();
    let addr = *C_LOC.get_or_init(|| unsafe {
        libc::newlocale(libc::LC_ALL_MASK, c"C".as_ptr(), ptr::null_mut()) as usize
    });
    addr as libc::locale_t
}

fn safe_locale(loc: libc::locale_t) -> libc::locale_t {
    if loc.is_null() || loc == LC_GLOBAL_LOCALE {
        c_locale()
    } else {
        loc
    }
}

macro_rules! locale_shims {
    ($( $name:ident ($($arg:ident : $ty:ty),*) -> $ret:ty; )*) => {{
        unsafe extern "C" {
            $( fn $name($($arg: $ty),*, loc: libc::locale_t) -> $ret; )*
        }
        let mut out: SymTable = Vec::new();
        $(
            {
                unsafe extern "C" fn shim($($arg: $ty),*, loc: libc::locale_t) -> $ret {
                    unsafe { $name($($arg),*, safe_locale(loc)) }
                }
                out.push((stringify!($name), shim as *mut c_void));
            }
        )*
        out
    }};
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
        unsafe { libc::sigemptyset(&raw mut g_act.sa_mask) };
        for sig in 1..=64 {
            if (a.sa_mask & (1u64 << (sig - 1))) != 0 {
                unsafe { libc::sigaddset(&raw mut g_act.sa_mask, sig) };
            }
        }
        &raw const g_act
    };

    let old_ptr = if oldact.is_null() {
        ptr::null_mut()
    } else {
        &raw mut g_old
    };

    let rc = unsafe { libc::sigaction(signum, act_ptr, old_ptr) };
    if rc == 0 && !oldact.is_null() {
        let mut mask = 0u64;
        for sig in 1..=64 {
            if unsafe { libc::sigismember(&raw const g_old.sa_mask, sig) } == 1 {
                mask |= 1u64 << (sig - 1);
            }
        }
        unsafe {
            (*oldact).sa_flags = g_old.sa_flags;
            (*oldact).pad = 0;
            (*oldact).sa_handler = g_old.sa_sigaction;
            (*oldact).sa_mask = mask;
            (*oldact).sa_restorer = g_old.sa_restorer.map_or(0, |f| f as usize);
        }
    }
    rc
}

#[repr(C)]
struct RawAddrinfo {
    ai_flags: c_int,
    ai_family: c_int,
    ai_socktype: c_int,
    ai_protocol: c_int,
    ai_addrlen: libc::socklen_t,
    _pad: u32,
    ptr1: *mut c_void, // glibc: ai_addr      / bionic: ai_canonname
    ptr2: *mut c_void, // glibc: ai_canonname / bionic: ai_addr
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

unsafe extern "C" fn bionic_getaddrinfo(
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
        g_hints.ai_flags = h.ai_flags;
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
    rc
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
            stderr,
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
    let val = match prop {
        "ro.build.version.sdk" => "35",
        "ro.build.version.release" => "15",
        "ro.product.model" => "Pixel 9a",
        "ro.product.manufacturer" => "Google",
        "ro.product.brand" => "google",
        "ro.product.device" | "ro.product.name" | "ro.hardware" => "tegu",
        "ro.product.cpu.abi" | "ro.product.cpu.abilist" | "ro.product.cpu.abilist64" => "arm64-v8a",
        "ro.build.characteristics" => "default",
        "persist.sys.locale" | "ro.product.locale" => "en-US",
        _ => "",
    };
    let bytes = val.as_bytes();
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), value.cast::<u8>(), bytes.len());
        *value.add(bytes.len()) = 0;
    }
    bytes.len() as c_int
}

unsafe extern "C" fn bionic_sysconf(name: c_int) -> c_long {
    let sc = match name {
        0x0000 => libc::_SC_ARG_MAX,
        0x0005 => libc::_SC_CHILD_MAX,
        0x0006 => libc::_SC_CLK_TCK,
        0x000a => libc::_SC_NGROUPS_MAX,
        0x000b => libc::_SC_OPEN_MAX,
        0x0026 => libc::_SC_IOV_MAX,
        0x0027 | 0x0028 => libc::_SC_PAGESIZE,
        0x004c => return 131_072,
        0x0060 => libc::_SC_NPROCESSORS_CONF,
        0x0061 => libc::_SC_NPROCESSORS_ONLN,
        0x0062 => libc::_SC_PHYS_PAGES,
        0x0063 => libc::_SC_AVPHYS_PAGES,
        0x006f => libc::_SC_HOST_NAME_MAX,
        other => other,
    };
    unsafe { libc::sysconf(sc) }
}

#[repr(C)]
struct BionicMallinfo {
    fields: [usize; 10],
}

fn stdio_shims() -> SymTable {
    shims! {
        data "__sF" => &raw mut BIONIC_SF,
        fn "fflush"(s: *mut c_void) -> c_int {
            unsafe { libc::fflush(if s.is_null() { ptr::null_mut() } else { unwrap_file(s) }) }
        },
        fn "fputs"(str_ptr: *const c_char, s: *mut c_void) -> c_int { unsafe { libc::fputs(str_ptr, unwrap_file(s)) } },
        fn "fputc"(c: c_int, s: *mut c_void) -> c_int { unsafe { libc::fputc(c, unwrap_file(s)) } },
        fn "fgetc"(s: *mut c_void) -> c_int { unsafe { libc::fgetc(unwrap_file(s)) } },
        fn "getc"(s: *mut c_void) -> c_int { unsafe { getc(unwrap_file(s)) } },
        fn "ungetc"(c: c_int, s: *mut c_void) -> c_int { unsafe { libc::ungetc(c, unwrap_file(s)) } },
        fn "fgets"(buf: *mut c_char, n: c_int, s: *mut c_void) -> *mut c_char { unsafe { libc::fgets(buf, n, unwrap_file(s)) } },
        fn "fwrite"(p: *const c_void, sz: usize, n: usize, s: *mut c_void) -> usize { unsafe { libc::fwrite(p, sz, n, unwrap_file(s)) } },
        fn "fread"(p: *mut c_void, sz: usize, n: usize, s: *mut c_void) -> usize { unsafe { libc::fread(p, sz, n, unwrap_file(s)) } },
        "fprintf" => bionic_fprintf,
        "vfprintf" => bionic_vfprintf,
        "fscanf" => bionic_fscanf,
        fn "fclose"(s: *mut c_void) -> c_int { unsafe { libc::fclose(unwrap_file(s)) } },
        fn "feof"(s: *mut c_void) -> c_int { unsafe { libc::feof(unwrap_file(s)) } },
        fn "ferror"(s: *mut c_void) -> c_int { unsafe { libc::ferror(unwrap_file(s)) } },
        fn "clearerr"(s: *mut c_void) { unsafe { libc::clearerr(unwrap_file(s)) }; },
        fn "fileno"(s: *mut c_void) -> c_int { unsafe { libc::fileno(unwrap_file(s)) } },
        fn "fseek"(s: *mut c_void, off: c_long, w: c_int) -> c_int { unsafe { libc::fseek(unwrap_file(s), off, w) } },
        fn "fseeko"(s: *mut c_void, off: libc::off_t, w: c_int) -> c_int { unsafe { libc::fseeko(unwrap_file(s), off, w) } },
        fn "ftell"(s: *mut c_void) -> c_long { unsafe { libc::ftell(unwrap_file(s)) } },
        fn "ftello"(s: *mut c_void) -> libc::off_t { unsafe { libc::ftello(unwrap_file(s)) } },
        fn "setvbuf"(s: *mut c_void, buf: *mut c_char, m: c_int, sz: usize) -> c_int { unsafe { libc::setvbuf(unwrap_file(s), buf, m, sz) } },
        fn "fputwc"(wc: libc::wchar_t, s: *mut c_void) -> c_uint { unsafe { fputwc(wc, unwrap_file(s)) } },
        fn "getwc"(s: *mut c_void) -> c_uint { unsafe { getwc(unwrap_file(s)) } },
        fn "ungetwc"(wc: c_uint, s: *mut c_void) -> c_uint { unsafe { ungetwc(wc, unwrap_file(s)) } },
    }
}

pub fn symbols() -> SymTable {
    let mut table = shims! {
        extend stdio_shims(),
        data "__stack_chk_guard" => (&raw const BIONIC_STACK_CHK_GUARD).cast_mut(),
        fn "__errno"() -> *mut c_int { unsafe { libc::__errno_location() } },
        fn "__assert"(f: *const c_char, line: c_int, expr: *const c_char) { unsafe { bionic_assert2(f, line, c"".as_ptr(), expr) }; },
        "__assert2" => bionic_assert2,
        fn "android_set_abort_message"(msg: *const c_char) {
            let m = if msg.is_null() { c"".as_ptr() } else { msg };
            unsafe { libc::fprintf(stderr, c"Abort message: %s\n".as_ptr(), m); }
        },
        "__system_property_get" => bionic_system_property_get,
        "sysconf" => bionic_sysconf,
        fn "__fread_chk"(buf: *mut c_void, sz: usize, n: usize, s: *mut c_void, _chk: usize) -> usize { unsafe { libc::fread(buf, sz, n, unwrap_file(s)) } },
        fn "__fwrite_chk"(p: *const c_void, sz: usize, n: usize, s: *mut c_void, _chk: usize) -> usize { unsafe { libc::fwrite(p, sz, n, unwrap_file(s)) } },
        fn "__write_chk"(fd: c_int, buf: *const c_void, n: usize, _chk: usize) -> isize { unsafe { libc::write(fd, buf, n) } },
        fn "__strlen_chk"(s: *const c_char, _chk: usize) -> usize { unsafe { libc::strlen(s) } },
        fn "__strchr_chk"(s: *const c_char, c: c_int, _chk: usize) -> *mut c_char { unsafe { libc::strchr(s, c) } },
        fn "__strncpy_chk2"(d: *mut c_char, s: *const c_char, n: usize, _c1: usize, _c2: usize) -> *mut c_char { unsafe { libc::strncpy(d, s, n) } },
        fn "__umask_chk"(m: libc::mode_t) -> libc::mode_t { unsafe { libc::umask(m) } },
        fn "__FD_CLR_chk"(fd: c_int, set: *mut libc::fd_set, _chk: usize) { unsafe { libc::FD_CLR(fd, set) }; },
        fn "__FD_ISSET_chk"(fd: c_int, set: *mut libc::fd_set, _chk: usize) -> c_int { i32::from(unsafe { libc::FD_ISSET(fd, set) }) },
        fn "__FD_SET_chk"(fd: c_int, set: *mut libc::fd_set, _chk: usize) { unsafe { libc::FD_SET(fd, set) }; },
        fn "__sendto_chk"(fd: c_int, b: *const c_void, l: usize, _bl: usize, f: c_int, to: *const libc::sockaddr, tl: libc::socklen_t) -> isize { unsafe { libc::sendto(fd, b, l, f, to, tl) } },
        fn "__gnu_strerror_r"(e: c_int, buf: *mut c_char, len: usize) -> *mut c_char { unsafe { libc::strerror_r(e, buf, len) }; buf },
        // bionic LP64 uses 8-byte sigset_t (glibc uses 128-byte)
        fn "sigemptyset"(set: *mut u64) -> c_int { if set.is_null() { -1 } else { unsafe { *set = 0 }; 0 } },
        fn "sigfillset"(set: *mut u64) -> c_int { if set.is_null() { -1 } else { unsafe { *set = !0u64 }; 0 } },
        fn "pthread_sigmask"(how: c_int, set: *const u64, oldset: *mut u64) -> c_int {
            if unsafe { libc::syscall(libc::SYS_rt_sigprocmask, how, set, oldset, 8usize) } == 0 { 0 } else { unsafe { *libc::__errno_location() } }
        },
        "sigaction" => bionic_sigaction,
        "getaddrinfo" => bionic_getaddrinfo,
        fn "freeaddrinfo"(res: *mut RawAddrinfo) { if !res.is_null() { unsafe { swap_addrinfo_list(res); libc::freeaddrinfo(res.cast()); } } },
        // misc ABI / locale guards
        fn "setjmp"(env: *mut c_void) -> c_int { unsafe { _setjmp(env) } },
        fn "sigsetjmp"(env: *mut c_void, _s: c_int) -> c_int { unsafe { _setjmp(env) } },
        fn "longjmp"(env: *mut c_void, val: c_int) -> ! { unsafe { _longjmp(env, val) } },
        fn "mallinfo"() -> BionicMallinfo { BionicMallinfo { fields: [0; 10] } },
        fn "newlocale"(mask: c_int, loc: *const c_char, base: libc::locale_t) -> libc::locale_t {
            let name = if loc.is_null() { c"C".as_ptr() } else { loc };
            let out = unsafe { libc::newlocale(mask, name, base) };
            if out.is_null() { c_locale() } else { out }
        },
        fn "freelocale"(loc: libc::locale_t) {
            if !loc.is_null() && loc != c_locale() && loc != LC_GLOBAL_LOCALE { unsafe { libc::freelocale(loc) }; }
        },
        fn "strtold_l"(nptr: *const c_char, endptr: *mut *mut c_char, _loc: libc::locale_t) -> c_double { unsafe { libc::strtod(nptr, endptr) } },
        stub zero => [
            "__cxa_atexit", "__cxa_finalize", "__cxa_thread_atexit_impl", "__register_atfork",
            "__gcov_dump", "__gcov_flush", "pthread_atfork", "__libc_init",
            "ZSTD_trace_compress_begin", "ZSTD_trace_compress_end",
            "ZSTD_trace_decompress_begin", "ZSTD_trace_decompress_end",
        ],
    };
    table.extend(locale_shims! {
        iswalpha_l(wc: c_uint) -> c_int;
        iswblank_l(wc: c_uint) -> c_int;
        iswcntrl_l(wc: c_uint) -> c_int;
        iswdigit_l(wc: c_uint) -> c_int;
        iswlower_l(wc: c_uint) -> c_int;
        iswprint_l(wc: c_uint) -> c_int;
        iswpunct_l(wc: c_uint) -> c_int;
        iswspace_l(wc: c_uint) -> c_int;
        iswupper_l(wc: c_uint) -> c_int;
        iswxdigit_l(wc: c_uint) -> c_int;
        towlower_l(wc: c_uint) -> c_uint;
        towupper_l(wc: c_uint) -> c_uint;
        strcoll_l(s1: *const c_char, s2: *const c_char) -> c_int;
        strxfrm_l(dst: *mut c_char, src: *const c_char, n: usize) -> usize;
        strftime_l(s: *mut c_char, max: usize, fmt: *const c_char, tm: *const libc::tm) -> usize;
        strtoll_l(nptr: *const c_char, endptr: *mut *mut c_char, base: c_int) -> libc::c_longlong;
        strtoull_l(nptr: *const c_char, endptr: *mut *mut c_char, base: c_int) -> libc::c_ulonglong;
        wcscoll_l(s1: *const libc::wchar_t, s2: *const libc::wchar_t) -> c_int;
        wcsxfrm_l(dst: *mut libc::wchar_t, src: *const libc::wchar_t, n: usize) -> usize;
    });
    table
}
