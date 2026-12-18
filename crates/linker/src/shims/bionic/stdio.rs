use std::ffi::{VaList, c_char, c_int, c_long, c_uint, c_void};
use std::ptr;

use crate::shims::SymTable;

static mut BIONIC_SF: [[u8; 152]; 3] = [[0; 152]; 3];

unsafe extern "C" {
    static mut stdin: *mut libc::FILE;
    static mut stdout: *mut libc::FILE;
    pub(super) static mut stderr: *mut libc::FILE;
    fn vfprintf(stream: *mut libc::FILE, fmt: *const c_char, ap: VaList) -> c_int;
    fn vfscanf(stream: *mut libc::FILE, fmt: *const c_char, ap: VaList) -> c_int;
    fn fputwc(wc: libc::wchar_t, stream: *mut libc::FILE) -> c_uint;
    fn getwc(stream: *mut libc::FILE) -> c_uint;
    fn ungetwc(wc: c_uint, stream: *mut libc::FILE) -> c_uint;
    fn getc(stream: *mut libc::FILE) -> c_int;
}

pub(super) unsafe fn unwrap_file(s: *mut c_void) -> *mut libc::FILE {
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

pub(super) fn stdio_shims() -> SymTable {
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
