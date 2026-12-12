use std::ffi::{CStr, VaList, c_char, c_int, c_long, c_uint, c_void};
use std::ptr;
use std::sync::OnceLock;

use super::SymTable;

static mut BIONIC_SF: [[u8; 152]; 3] = [[0; 152]; 3];
static BIONIC_STACK_CHK_GUARD: usize = 0x595e_9fbd_94fd_a766;
const LC_GLOBAL_LOCALE: libc::locale_t = ptr::without_provenance_mut(usize::MAX);
const SIGMASK_SAVED_MAGIC: u64 = 0x5349_474d_4153_4b31;

// glibc _setjmp only writes __jmpbuf + __mask_was_saved (0..68 on x86_64, 0..180 on aarch64),
// leaving 16 bytes inside Bionic's jmp_buf tail for saved-mask magic and 8-byte kernel sigset
#[cfg(target_arch = "x86_64")]
const SIGMASK_FLAG_OFFSET: usize = 0x48;
#[cfg(target_arch = "aarch64")]
const SIGMASK_FLAG_OFFSET: usize = 0xb8;
const SIGMASK_VAL_OFFSET: usize = SIGMASK_FLAG_OFFSET + 8;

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
    fn __cxa_thread_atexit_impl(
        dtor: unsafe extern "C" fn(*mut c_void),
        obj: *mut c_void,
        dso_handle: *mut c_void,
    ) -> c_int;
    #[cfg(target_arch = "x86_64")]
    fn strtod_l(nptr: *const c_char, endptr: *mut *mut c_char, loc: libc::locale_t) -> f64;
    #[cfg(target_arch = "aarch64")]
    fn strtold_l(nptr: *const c_char, endptr: *mut *mut c_char, loc: libc::locale_t);
}

static HOST_DSO_ANCHOR: u8 = 0;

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

#[cfg(target_arch = "aarch64")]
unsafe extern "C" fn resolve_locale(loc: libc::locale_t) -> libc::locale_t {
    safe_locale(loc)
}

unsafe extern "C" fn bionic_sigsetjmp_prepare(env: *mut u8, savemask: c_int) {
    unsafe {
        let flag = env.add(SIGMASK_FLAG_OFFSET);
        if savemask != 0 {
            let mut mask = 0u64;
            let rc = libc::syscall(
                libc::SYS_rt_sigprocmask,
                libc::SIG_SETMASK,
                ptr::null::<u64>(),
                &raw mut mask,
                8usize,
            );
            if rc == 0 {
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
unsafe extern "C" fn bionic_sigsetjmp(_env: *mut c_void, _savemask: c_int) -> c_int {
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
unsafe extern "C" fn bionic_sigsetjmp(_env: *mut c_void, _savemask: c_int) -> c_int {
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
unsafe extern "C" fn bionic_setjmp(_env: *mut c_void) -> c_int {
    core::arch::naked_asm!(
        "mov esi, 1",
        "jmp {sigsetjmp}",
        sigsetjmp = sym bionic_sigsetjmp,
    );
}

#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn bionic_setjmp(_env: *mut c_void) -> c_int {
    core::arch::naked_asm!(
        "mov w1, #1",
        "b {sigsetjmp}",
        sigsetjmp = sym bionic_sigsetjmp,
    );
}

#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
unsafe extern "C" fn bionic_underscore_setjmp(_env: *mut c_void) -> c_int {
    core::arch::naked_asm!(
        "xor esi, esi",
        "jmp {sigsetjmp}",
        sigsetjmp = sym bionic_sigsetjmp,
    );
}

#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn bionic_underscore_setjmp(_env: *mut c_void) -> c_int {
    core::arch::naked_asm!(
        "mov w1, #0",
        "b {sigsetjmp}",
        sigsetjmp = sym bionic_sigsetjmp,
    );
}

unsafe extern "C" fn bionic_longjmp(env: *mut c_void, val: c_int) -> ! {
    unsafe {
        let base = env.cast::<u8>();
        let mut flag_bytes = [0u8; 8];
        ptr::copy_nonoverlapping(base.add(SIGMASK_FLAG_OFFSET), flag_bytes.as_mut_ptr(), 8);
        if u64::from_ne_bytes(flag_bytes) == SIGMASK_SAVED_MAGIC {
            let mut mask_bytes = [0u8; 8];
            ptr::copy_nonoverlapping(base.add(SIGMASK_VAL_OFFSET), mask_bytes.as_mut_ptr(), 8);
            let mask = u64::from_ne_bytes(mask_bytes);
            libc::syscall(
                libc::SYS_rt_sigprocmask,
                libc::SIG_SETMASK,
                &raw const mask,
                ptr::null_mut::<u64>(),
                8usize,
            );
        }
        _longjmp(env, val)
    }
}

#[cfg(target_arch = "x86_64")]
fn f64_to_f128_bits(v: f64) -> u128 {
    let bits = v.to_bits();
    let sign = u128::from(bits >> 63) << 127;
    let exp = (bits >> 52) & 0x7ff;
    let frac = bits & ((1u64 << 52) - 1);
    if exp == 0 {
        if frac == 0 {
            return sign;
        }
        let lz = frac.leading_zeros() - 11;
        let norm_frac = (frac << lz) & ((1u64 << 52) - 1);
        let f128_exp = 16_383u128 - 1_022 - u128::from(lz);
        return sign | (f128_exp << 112) | (u128::from(norm_frac) << 60);
    }
    if exp == 0x7ff {
        return sign | (0x7fffu128 << 112) | (u128::from(frac) << 60);
    }
    let f128_exp = u128::from(exp) + (16_383 - 1_023);
    sign | (f128_exp << 112) | (u128::from(frac) << 60)
}

#[cfg(target_arch = "x86_64")]
#[allow(improper_ctypes_definitions)]
unsafe extern "C" fn bionic_strtold_l(
    nptr: *const c_char,
    endptr: *mut *mut c_char,
    loc: libc::locale_t,
) -> core::arch::x86_64::__m128i {
    let val = unsafe { strtod_l(nptr, endptr, safe_locale(loc)) };
    unsafe { std::mem::transmute::<u128, core::arch::x86_64::__m128i>(f64_to_f128_bits(val)) }
}

#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn bionic_strtold_l(
    _nptr: *const c_char,
    _endptr: *mut *mut c_char,
    _loc: libc::locale_t,
) {
    core::arch::naked_asm!(
        "stp x0, x1, [sp, #-32]!",
        "str x30, [sp, #16]",
        "mov x0, x2",
        "bl {resolve}",
        "mov x2, x0",
        "ldr x30, [sp, #16]",
        "ldp x0, x1, [sp], #32",
        "b {target}",
        resolve = sym resolve_locale,
        target = sym strtold_l,
    );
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
        "setjmp" => bionic_setjmp,
        "_setjmp" => bionic_underscore_setjmp,
        "sigsetjmp" => bionic_sigsetjmp,
        "longjmp" => bionic_longjmp,
        "siglongjmp" => bionic_longjmp,
        fn "mallinfo"() -> BionicMallinfo { BionicMallinfo { fields: [0; 10] } },
        fn "newlocale"(mask: c_int, loc: *const c_char, base: libc::locale_t) -> libc::locale_t {
            if loc.is_null() {
                unsafe { *libc::__errno_location() = libc::EINVAL };
                return ptr::null_mut();
            }
            let host_base = if base == LC_GLOBAL_LOCALE { ptr::null_mut() } else { base };
            unsafe { libc::newlocale(mask, loc, host_base) }
        },
        fn "freelocale"(loc: libc::locale_t) {
            if !loc.is_null() && loc != c_locale() && loc != LC_GLOBAL_LOCALE { unsafe { libc::freelocale(loc) }; }
        },
        "strtold_l" => bionic_strtold_l,
        fn "__cxa_thread_atexit_impl"(
            dtor: Option<unsafe extern "C" fn(*mut c_void)>,
            obj: *mut c_void,
            _dso: *mut c_void,
        ) -> c_int {
            let Some(dtor) = dtor else {
                return -1;
            };
            // pass a non-null host symbol so glibc initializes its per-thread link_map cache
            // on fresh pthread_create threads while still running in the C++ TLS exit phase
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn find_sym(name: &str) -> *mut c_void {
        symbols().into_iter().find(|(k, _)| *k == name).unwrap().1
    }

    fn get_sigmask() -> u64 {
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
                unsafe {
                    libc::pthread_setspecific(ctx.posix_key, ptr::without_provenance(0xbeef))
                },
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
}
