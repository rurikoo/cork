use std::ffi::{c_char, c_int, c_uint, c_void};
use std::ptr;
use std::sync::OnceLock;

use crate::shims::SymTable;

pub(super) const LC_GLOBAL_LOCALE: libc::locale_t = ptr::without_provenance_mut(usize::MAX);

unsafe extern "C" {
    #[cfg(target_arch = "x86_64")]
    fn strtod_l(nptr: *const c_char, endptr: *mut *mut c_char, loc: libc::locale_t) -> f64;
    #[cfg(target_arch = "aarch64")]
    fn strtold_l(nptr: *const c_char, endptr: *mut *mut c_char, loc: libc::locale_t);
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
pub(super) unsafe extern "C" fn bionic_strtold_l(
    nptr: *const c_char,
    endptr: *mut *mut c_char,
    loc: libc::locale_t,
) -> core::arch::x86_64::__m128i {
    let val = unsafe { strtod_l(nptr, endptr, safe_locale(loc)) };
    unsafe { std::mem::transmute::<u128, core::arch::x86_64::__m128i>(f64_to_f128_bits(val)) }
}

#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
pub(super) unsafe extern "C" fn bionic_strtold_l(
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

pub(super) fn locale_table() -> SymTable {
    shims! {
        fn "newlocale"(mask: c_int, loc: *const c_char, base: libc::locale_t) -> libc::locale_t {
            if loc.is_null() {
                unsafe { *libc::__errno_location() = libc::EINVAL };
                return ptr::null_mut();
            }
            let host_base = if base == LC_GLOBAL_LOCALE { ptr::null_mut() } else { base };
            unsafe { libc::newlocale(mask, loc, host_base) }
        },
        fn "freelocale"(loc: libc::locale_t) {
            if !loc.is_null() && loc != c_locale() && loc != LC_GLOBAL_LOCALE {
                unsafe { libc::freelocale(loc) };
            }
        },
        "strtold_l" => bionic_strtold_l,
        extend locale_shims! {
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
        },
    }
}
