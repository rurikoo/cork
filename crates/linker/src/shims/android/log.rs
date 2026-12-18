use std::ffi::{VaList, c_char, c_int};

use crate::shims::SymTable;

unsafe extern "C" {
    static mut stdout: *mut libc::FILE;
    fn printf(fmt: *const c_char, _: ...) -> c_int;
    fn vprintf(fmt: *const c_char, ap: VaList) -> c_int;
    fn putchar(c: c_int) -> c_int;
}

fn tag_or_default(tag: *const c_char) -> *const c_char {
    if tag.is_null() {
        c"android".as_ptr()
    } else {
        tag
    }
}

unsafe extern "C" fn log_print(
    _prio: c_int,
    tag: *const c_char,
    fmt: *const c_char,
    args: ...
) -> c_int {
    unsafe {
        printf(c"[%s] ".as_ptr(), tag_or_default(tag));
        vprintf(fmt, args);
        putchar(10);
        libc::fflush(stdout);
    }
    0
}

unsafe extern "C" fn log_write(_prio: c_int, tag: *const c_char, text: *const c_char) -> c_int {
    let msg = if text.is_null() { c"".as_ptr() } else { text };
    unsafe {
        printf(c"[%s] %s\n".as_ptr(), tag_or_default(tag), msg);
        libc::fflush(stdout);
    }
    0
}

unsafe extern "C" fn log_vprint(
    _prio: c_int,
    tag: *const c_char,
    fmt: *const c_char,
    ap: VaList,
) -> c_int {
    unsafe {
        printf(c"[%s] ".as_ptr(), tag_or_default(tag));
        vprintf(fmt, ap);
        putchar(10);
        libc::fflush(stdout);
    }
    0
}

unsafe extern "C" fn log_assert(
    cond: *const c_char,
    tag: *const c_char,
    fmt: *const c_char,
    args: ...
) -> ! {
    let cond_str = if cond.is_null() { c"".as_ptr() } else { cond };
    unsafe {
        printf(c"[%s] ASSERT(%s): ".as_ptr(), tag_or_default(tag), cond_str);
        if !fmt.is_null() {
            vprintf(fmt, args);
        }
        putchar(10);
        libc::fflush(stdout);
        libc::abort();
    }
}

pub fn liblog() -> SymTable {
    shims! {
        "__android_log_print" => log_print,
        "__android_log_write" => log_write,
        "__android_log_vprint" => log_vprint,
        fn "__android_log_buf_write"(_id: c_int, prio: c_int, tag: *const c_char, text: *const c_char) -> c_int {
            unsafe { log_write(prio, tag, text) }
        },
        "__android_log_assert" => log_assert,
    }
}
