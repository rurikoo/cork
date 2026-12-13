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
    use std::path::PathBuf;
    use std::sync::Arc;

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

    #[test]
    fn setup_roblox_jni_wires_classloader_and_build() {
        let vm = JniVm::new().expect("usagi VM init");
        let cfg = roblox::RobloxConfig {
            files_dir: PathBuf::from("/tmp/files"),
            cache_dir: PathBuf::from("/tmp/cache"),
            external_dir: PathBuf::from("/tmp/ext"),
            assets_dir: PathBuf::from("/tmp/assets"),
            base_url: "https://www.roblox.com/".to_string(),
            roblox_version: "2.749.1427".to_string(),
            package_name: "com.roblox.client".to_string(),
            abi: "x86_64".to_string(),
            metrics: Arc::new(WindowMetrics::headless_default()),
        };
        let handles = roblox::setup_roblox_jni(vm.vm(), &cfg).expect("setup_roblox_jni");
        let env = vm.env().expect("env");
        let ver = env.find_class("android/os/Build$VERSION").unwrap();
        let sdk = ver.static_field("SDK_INT", "I").unwrap().get(None).unwrap();
        assert!(matches!(sdk, usagi::Output::Int(35)));

        let build_cls = env.find_class("android/os/Build").unwrap();
        let usagi::Output::String(Some(cpu_abi)) = build_cls
            .static_field("CPU_ABI", "Ljava/lang/String;")
            .unwrap()
            .get(None)
            .unwrap()
        else {
            panic!("expected CPU_ABI string");
        };
        assert_eq!(cpu_abi.to_string_lossy().unwrap(), "x86_64");

        let act = handles.activity.as_object(&env).unwrap();
        let ctx_cls = env.find_class("android/content/Context").unwrap();
        let get_cl = ctx_cls
            .method("getClassLoader", "()Ljava/lang/ClassLoader;")
            .unwrap();
        let usagi::Output::Object(Some(cl)) = get_cl.call(Some(&act), &[]).unwrap() else {
            panic!("expected non-null ClassLoader object");
        };
        let cl_cls = env.find_class("java/lang/ClassLoader").unwrap();
        let load_cls = cl_cls
            .method("loadClass", "(Ljava/lang/String;)Ljava/lang/Class;")
            .unwrap();
        let name = env
            .new_string("com.roblox.platform.util.DeviceUtils")
            .unwrap();
        let loaded = load_cls
            .call(Some(&cl), &[usagi::Value::String(name)])
            .unwrap();
        assert!(matches!(
            loaded,
            usagi::Output::Class(Some(_)) | usagi::Output::Object(Some(_))
        ));

        let cfg_obj = handles.configuration.as_object(&env).unwrap();
        let cfg_cls = env.find_class("android/content/res/Configuration").unwrap();
        assert!(matches!(
            cfg_cls
                .field("screenWidthDp", "I")
                .unwrap()
                .get(Some(&cfg_obj))
                .unwrap(),
            usagi::Output::Int(640)
        ));
        assert!(matches!(
            cfg_cls
                .field("screenHeightDp", "I")
                .unwrap()
                .get(Some(&cfg_obj))
                .unwrap(),
            usagi::Output::Int(360)
        ));

        let init_obj = handles.init_params.as_object(&env).unwrap();
        let init_cls = env
            .find_class("com/roblox/engine/jni/autovalue/InitParams")
            .unwrap();
        let usagi::Output::String(Some(ua)) = init_cls
            .method("userAgent", "()Ljava/lang/String;")
            .unwrap()
            .call(Some(&init_obj), &[])
            .unwrap()
        else {
            panic!("expected userAgent string");
        };
        assert_eq!(
            ua.to_string_lossy().unwrap(),
            "Roblox/AndroidApp/2.749.1427 (Android 15)"
        );

        for (class_name, obj) in [
            (
                "com/roblox/engine/jni/model/DeviceParams",
                handles.device_params.as_object(&env).unwrap(),
            ),
            (
                "com/roblox/engine/jni/model/DeviceStaticParams",
                handles.device_static_params.as_object(&env).unwrap(),
            ),
        ] {
            let cls = env.find_class(class_name).unwrap();
            let usagi::Output::String(Some(os_ver)) = cls
                .field("osVersion", "Ljava/lang/String;")
                .unwrap()
                .get(Some(&obj))
                .unwrap()
            else {
                panic!("expected {class_name}.osVersion string");
            };
            assert_eq!(os_ver.to_string_lossy().unwrap(), "35");
        }
    }

    #[test]
    fn window_metrics_updates_jni_getters_live() {
        let vm = JniVm::new().expect("usagi VM init");
        let metrics = Arc::new(WindowMetrics::headless_default());
        let cfg = roblox::RobloxConfig {
            files_dir: PathBuf::from("/tmp/files"),
            cache_dir: PathBuf::from("/tmp/cache"),
            external_dir: PathBuf::from("/tmp/ext"),
            assets_dir: PathBuf::from("/tmp/assets"),
            base_url: "https://www.roblox.com/".to_string(),
            roblox_version: "2.749.1427".to_string(),
            package_name: "com.roblox.client".to_string(),
            abi: "x86_64".to_string(),
            metrics: Arc::clone(&metrics),
        };
        let handles = roblox::setup_roblox_jni(vm.vm(), &cfg).expect("setup_roblox_jni");
        let env = vm.env().expect("env");

        assert!(metrics.update(900, 1500, 1.5));

        let res_cls = env.find_class("android/content/res/Resources").unwrap();
        let ctx_cls = env.find_class("android/content/Context").unwrap();
        let act = handles.activity.as_object(&env).unwrap();
        let usagi::Output::Object(Some(res_obj)) = ctx_cls
            .method("getResources", "()Landroid/content/res/Resources;")
            .unwrap()
            .call(Some(&act), &[])
            .unwrap()
        else {
            panic!("expected Resources object");
        };
        let usagi::Output::Object(Some(dm_obj)) = res_cls
            .method("getDisplayMetrics", "()Landroid/util/DisplayMetrics;")
            .unwrap()
            .call(Some(&res_obj), &[])
            .unwrap()
        else {
            panic!("expected DisplayMetrics object");
        };

        let dm_cls = env.find_class("android/util/DisplayMetrics").unwrap();
        assert!(matches!(
            dm_cls
                .field("widthPixels", "I")
                .unwrap()
                .get(Some(&dm_obj))
                .unwrap(),
            usagi::Output::Int(900)
        ));
        assert!(matches!(
            dm_cls
                .field("heightPixels", "I")
                .unwrap()
                .get(Some(&dm_obj))
                .unwrap(),
            usagi::Output::Int(1500)
        ));
        assert!(matches!(
            dm_cls
                .field("densityDpi", "I")
                .unwrap()
                .get(Some(&dm_obj))
                .unwrap(),
            usagi::Output::Int(240)
        ));
        let usagi::Output::Float(density) = dm_cls
            .field("density", "F")
            .unwrap()
            .get(Some(&dm_obj))
            .unwrap()
        else {
            panic!("expected density float");
        };
        assert!((density - 1.5).abs() < f32::EPSILON);
        let usagi::Output::Float(scaled) = dm_cls
            .field("scaledDensity", "F")
            .unwrap()
            .get(Some(&dm_obj))
            .unwrap()
        else {
            panic!("expected scaledDensity float");
        };
        assert!((scaled - 1.5).abs() < f32::EPSILON);
        let usagi::Output::Float(xdpi) = dm_cls
            .field("xdpi", "F")
            .unwrap()
            .get(Some(&dm_obj))
            .unwrap()
        else {
            panic!("expected xdpi float");
        };
        assert!((xdpi - 240.0).abs() < f32::EPSILON);
        let usagi::Output::Float(ydpi) = dm_cls
            .field("ydpi", "F")
            .unwrap()
            .get(Some(&dm_obj))
            .unwrap()
        else {
            panic!("expected ydpi float");
        };
        assert!((ydpi - 240.0).abs() < f32::EPSILON);

        let cfg_obj = handles.configuration.as_object(&env).unwrap();
        let cfg_cls = env.find_class("android/content/res/Configuration").unwrap();
        assert!(matches!(
            cfg_cls
                .field("orientation", "I")
                .unwrap()
                .get(Some(&cfg_obj))
                .unwrap(),
            usagi::Output::Int(1)
        ));
        assert!(matches!(
            cfg_cls
                .field("densityDpi", "I")
                .unwrap()
                .get(Some(&cfg_obj))
                .unwrap(),
            usagi::Output::Int(240)
        ));
        assert!(matches!(
            cfg_cls
                .field("screenWidthDp", "I")
                .unwrap()
                .get(Some(&cfg_obj))
                .unwrap(),
            usagi::Output::Int(600)
        ));
        assert!(matches!(
            cfg_cls
                .field("screenHeightDp", "I")
                .unwrap()
                .get(Some(&cfg_obj))
                .unwrap(),
            usagi::Output::Int(1000)
        ));

        let dp_obj = handles.device_params.as_object(&env).unwrap();
        let dp_cls = env
            .find_class("com/roblox/engine/jni/model/DeviceParams")
            .unwrap();
        assert!(matches!(
            dp_cls
                .field("displayPhysicalWidthPixels", "I")
                .unwrap()
                .get(Some(&dp_obj))
                .unwrap(),
            usagi::Output::Int(900)
        ));
        assert!(matches!(
            dp_cls
                .field("displayPhysicalHeightPixels", "I")
                .unwrap()
                .get(Some(&dp_obj))
                .unwrap(),
            usagi::Output::Int(1500)
        ));
        let usagi::Output::String(Some(res_str)) = dp_cls
            .field("displayResolution", "Ljava/lang/String;")
            .unwrap()
            .get(Some(&dp_obj))
            .unwrap()
        else {
            panic!("expected displayResolution string");
        };
        assert_eq!(res_str.to_string_lossy().unwrap(), "900x1500");

        let pp_obj = handles.platform_params.as_object(&env).unwrap();
        let pp_cls = env
            .find_class("com/roblox/engine/jni/model/PlatformParams")
            .unwrap();
        let usagi::Output::Float(dpi_scale) = pp_cls
            .field("dpiScale", "F")
            .unwrap()
            .get(Some(&pp_obj))
            .unwrap()
        else {
            panic!("expected dpiScale float");
        };
        assert!((dpi_scale - 1.5).abs() < f32::EPSILON);
    }
}
