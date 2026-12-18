use std::ffi::{c_char, c_int, c_void};
use std::ptr;

pub type SymTable = Vec<(&'static str, *mut c_void)>;

/// pointer wrapper for NDK's 'extern const char*' key variables
#[repr(transparent)]
pub(crate) struct KeyPtr(pub *const c_char);
unsafe impl Sync for KeyPtr {}

pub(crate) unsafe extern "C" fn stub_zero() -> c_int {
    0
}

pub(crate) unsafe extern "C" fn stub_neg1() -> isize {
    -1
}

pub(crate) unsafe extern "C" fn stub_null() -> *mut c_void {
    ptr::null_mut()
}

macro_rules! shims {
    (@push $v:ident,) => {};
    (@push $v:ident, $name:literal => $func:path , $($rest:tt)*) => {
        $v.push(($name, $func as *mut ::std::ffi::c_void));
        shims!(@push $v, $($rest)*);
    };
    (@push $v:ident, data $name:literal => $ptr:expr , $($rest:tt)*) => {
        $v.push(($name, ($ptr).cast()));
        shims!(@push $v, $($rest)*);
    };
    (@push $v:ident, cstr_ptr $name:literal => $lit:literal , $($rest:tt)*) => {
        {
            static KEY: crate::shims::KeyPtr = crate::shims::KeyPtr($lit.as_ptr());
            $v.push(($name, (&raw const KEY).cast_mut().cast()));
        }
        shims!(@push $v, $($rest)*);
    };
    (@push $v:ident, fn $name:literal ( $($arg:ident : $ty:ty),* $(,)? ) $(-> $ret:ty)? $body:block , $($rest:tt)*) => {
        {
            unsafe extern "C" fn shim($($arg: $ty),*) $(-> $ret)? $body
            $v.push(($name, shim as *mut ::std::ffi::c_void));
        }
        shims!(@push $v, $($rest)*);
    };
    (@push $v:ident, stub zero => [$($name:literal),* $(,)?] , $($rest:tt)*) => {
        $( $v.push(($name, crate::shims::stub_zero as *mut ::std::ffi::c_void)); )*
        shims!(@push $v, $($rest)*);
    };
    (@push $v:ident, stub neg1 => [$($name:literal),* $(,)?] , $($rest:tt)*) => {
        $( $v.push(($name, crate::shims::stub_neg1 as *mut ::std::ffi::c_void)); )*
        shims!(@push $v, $($rest)*);
    };
    (@push $v:ident, stub null => [$($name:literal),* $(,)?] , $($rest:tt)*) => {
        $( $v.push(($name, crate::shims::stub_null as *mut ::std::ffi::c_void)); )*
        shims!(@push $v, $($rest)*);
    };
    (@push $v:ident, extend $expr:expr , $($rest:tt)*) => {
        $v.extend($expr);
        shims!(@push $v, $($rest)*);
    };
    ($($tt:tt)*) => {{
        let mut v: crate::shims::SymTable = Vec::new();
        shims!(@push v, $($tt)*);
        v
    }};
}

mod android;
mod bionic;
mod egl;
mod pthread;
mod stubs;
mod sysconf;

pub use android::{
    ALOOPER_EVENT_INPUT, LooperCallback, add_thread_looper_fd, poll_thread_looper,
    prepare_thread_looper, remove_thread_looper_fd, set_assets_dir,
};
pub use bionic::set_abi;
pub use egl::{egl_swap_count, is_headless_surface, set_headless_surface};

#[must_use]
pub fn libc_shims() -> SymTable {
    let mut table = bionic::symbols();
    table.extend(pthread::symbols());
    table
}

/// build EGL shims backed by a host libEGL.so.1 handle, if available
pub unsafe fn egl_shims(h_libegl: *mut c_void) -> SymTable {
    unsafe { egl::symbols(h_libegl) }
}

#[must_use]
pub fn static_libraries() -> Vec<(&'static str, SymTable)> {
    vec![
        ("liblog.so", android::liblog()),
        ("libandroid.so", android::libandroid()),
        ("libOpenSLES.so", stubs::opensles()),
        ("libOpenMAXAL.so", stubs::openmaxal()),
        ("libmediandk.so", stubs::mediandk()),
        ("libjnigraphics.so", stubs::jnigraphics()),
    ]
}
