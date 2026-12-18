#![allow(unsafe_code)]

pub mod metrics;
pub mod roblox;

use std::ffi::c_void;
use std::ptr;

pub use jni_sys;
pub use metrics::{
    DEFAULT_DPI_SCALE, DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH, WindowMetrics,
    WindowMetricsSnapshot,
};
pub use usagi;

/// proxy JVM passed to guest native libraries
#[repr(C)]
struct ProxyJavaVm {
    exposed: jni_sys::JavaVM,
    real_vm: *mut jni_sys::JavaVM,
    orig_vtable: jni_sys::JNIInvokeInterface_,
    vtable: Box<jni_sys::JNIInvokeInterface_>,
}

unsafe fn proxy_ref<'a>(vm: *mut jni_sys::JavaVM) -> &'a ProxyJavaVm {
    unsafe { &*vm.cast::<ProxyJavaVm>() }
}

unsafe extern "system" fn proxy_destroy_java_vm(vm: *mut jni_sys::JavaVM) -> jni_sys::jint {
    let p = unsafe { proxy_ref(vm) };
    unsafe { (p.orig_vtable.v1_4.DestroyJavaVM)(p.real_vm) }
}

unsafe extern "system" fn proxy_attach_current_thread(
    vm: *mut jni_sys::JavaVM,
    penv: *mut *mut c_void,
    args: *mut c_void,
) -> jni_sys::jint {
    let p = unsafe { proxy_ref(vm) };
    unsafe { (p.orig_vtable.v1_4.AttachCurrentThread)(p.real_vm, penv, args) }
}

unsafe extern "system" fn proxy_detach_current_thread(vm: *mut jni_sys::JavaVM) -> jni_sys::jint {
    let p = unsafe { proxy_ref(vm) };
    unsafe { (p.orig_vtable.v1_4.DetachCurrentThread)(p.real_vm) }
}

unsafe extern "system" fn proxy_get_env(
    vm: *mut jni_sys::JavaVM,
    penv: *mut *mut c_void,
    version: jni_sys::jint,
) -> jni_sys::jint {
    let p = unsafe { proxy_ref(vm) };
    unsafe { (p.orig_vtable.v1_4.GetEnv)(p.real_vm, penv, version) }
}

unsafe extern "system" fn proxy_attach_current_thread_as_daemon(
    vm: *mut jni_sys::JavaVM,
    penv: *mut *mut c_void,
    args: *mut c_void,
) -> jni_sys::jint {
    let p = unsafe { proxy_ref(vm) };
    unsafe { (p.orig_vtable.v1_4.AttachCurrentThreadAsDaemon)(p.real_vm, penv, args) }
}

/// wrapper around `usagi::Vm` for pseudo-JNI
pub struct JniVm {
    vm: usagi::Vm,
    proxy: Box<ProxyJavaVm>,
}

unsafe impl Send for JniVm {}
unsafe impl Sync for JniVm {}

impl JniVm {
    /// initialize a new fake JVM backed by usagi
    pub fn new() -> Result<Self, usagi::Error> {
        let vm = usagi::Vm::new()?;
        let real_vm = vm.get_java_vm()?.as_ptr();
        let orig_vtable = unsafe { ptr::read(*real_vm) };
        let mut vtable = Box::new(unsafe { ptr::read(*real_vm) });
        vtable.v1_4.DestroyJavaVM = proxy_destroy_java_vm;
        vtable.v1_4.AttachCurrentThread = proxy_attach_current_thread;
        vtable.v1_4.DetachCurrentThread = proxy_detach_current_thread;
        vtable.v1_4.GetEnv = proxy_get_env;
        vtable.v1_4.AttachCurrentThreadAsDaemon = proxy_attach_current_thread_as_daemon;
        let vtable_ptr: *const jni_sys::JNIInvokeInterface_ = &raw const *vtable;
        let proxy = Box::new(ProxyJavaVm {
            exposed: vtable_ptr,
            real_vm,
            orig_vtable,
            vtable,
        });
        Ok(Self { vm, proxy })
    }

    /// access the underlying `usagi::Vm`
    pub fn vm(&self) -> &usagi::Vm {
        &self.vm
    }

    /// borrow a JNI environment for the current attached thread
    pub fn env(&self) -> Result<usagi::Env<'_>, usagi::Error> {
        self.vm.env()
    }

    /// retrieve the proxy `JavaVM*` pointer safe to pass to `JNI_OnLoad`
    pub fn java_vm(&self) -> Result<*mut c_void, usagi::Error> {
        let ptr: *const ProxyJavaVm = &raw const *self.proxy;
        Ok(ptr.cast_mut().cast())
    }

    /// retrieve the raw `JNIEnv`* pointer for the current thread
    pub fn jni_env(&self) -> Result<*mut c_void, usagi::Error> {
        Ok(self.vm.env()?.raw_jni_env().as_ptr().cast())
    }

    /// dump all JNI classes/methods/fields touched by native code to path
    pub fn generate_class_dump(&self, path: &str) -> Result<(), usagi::Error> {
        self.vm.generate_class_dump(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_usagi_vm() {
        let vm = JniVm::new().expect("usagi VM init");
        assert!(!vm.java_vm().unwrap().is_null());
        assert!(!vm.jni_env().unwrap().is_null());
    }

    #[test]
    fn proxy_java_vm_survives_vtable_hook() {
        let vm = JniVm::new().expect("usagi VM init");
        let raw_vm = vm.java_vm().unwrap().cast::<jni_sys::JavaVM>();

        // simulate rblx's JNI_OnLoad replacing vm->functions with a custom table
        let orig_get_env = unsafe { (**raw_vm).v1_4.GetEnv };
        let mut hooked: jni_sys::JNIInvokeInterface_ = unsafe { std::mem::zeroed() };
        hooked.v1_4.GetEnv = orig_get_env;
        unsafe { *raw_vm = &raw const hooked };

        let mut env_out: *mut c_void = ptr::null_mut();
        let rc = unsafe { orig_get_env(raw_vm, &raw mut env_out, jni_sys::JNI_VERSION_1_6) };
        assert_eq!(rc, jni_sys::JNI_OK);
        assert!(!env_out.is_null());
    }
}
