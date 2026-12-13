use std::path::PathBuf;
use std::sync::Arc;

use super::{RobloxConfig, setup_roblox_jni};
use crate::{JniVm, WindowMetrics};

fn test_config(metrics: Arc<WindowMetrics>) -> RobloxConfig {
    RobloxConfig {
        files_dir: PathBuf::from("/tmp/files"),
        cache_dir: PathBuf::from("/tmp/cache"),
        external_dir: PathBuf::from("/tmp/ext"),
        assets_dir: PathBuf::from("/tmp/assets"),
        base_url: "https://www.roblox.com/".to_string(),
        roblox_version: "2.749.1427".to_string(),
        package_name: "com.roblox.client".to_string(),
        abi: "x86_64".to_string(),
        metrics,
    }
}

fn int_field(cls: &usagi::Class<'_>, obj: &usagi::Object<'_>, name: &str) -> i32 {
    let usagi::Output::Int(v) = cls.field(name, "I").unwrap().get(Some(obj)).unwrap() else {
        panic!("expected int field {name}");
    };
    v
}

fn float_field(cls: &usagi::Class<'_>, obj: &usagi::Object<'_>, name: &str) -> f32 {
    let usagi::Output::Float(v) = cls.field(name, "F").unwrap().get(Some(obj)).unwrap() else {
        panic!("expected float field {name}");
    };
    v
}

#[test]
fn setup_roblox_jni_wires_classloader_and_build() {
    let vm = JniVm::new().expect("usagi VM init");
    let cfg = test_config(Arc::new(WindowMetrics::headless_default()));
    let handles = setup_roblox_jni(vm.vm(), &cfg).expect("setup_roblox_jni");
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

    let get_app_ctx = ctx_cls
        .method("getApplicationContext", "()Landroid/content/Context;")
        .unwrap();
    assert!(matches!(
        get_app_ctx.call(Some(&act), &[]).unwrap(),
        usagi::Output::Object(Some(_))
    ));

    let cfg_obj = handles.configuration.as_object(&env).unwrap();
    let cfg_cls = env.find_class("android/content/res/Configuration").unwrap();
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "screenWidthDp"), 640);
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "screenHeightDp"), 360);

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
    let cfg = test_config(Arc::clone(&metrics));
    let handles = setup_roblox_jni(vm.vm(), &cfg).expect("setup_roblox_jni");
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
    assert_eq!(int_field(&dm_cls, &dm_obj, "widthPixels"), 900);
    assert_eq!(int_field(&dm_cls, &dm_obj, "heightPixels"), 1500);
    assert_eq!(int_field(&dm_cls, &dm_obj, "densityDpi"), 240);
    assert!((float_field(&dm_cls, &dm_obj, "density") - 1.5).abs() < f32::EPSILON);
    assert!((float_field(&dm_cls, &dm_obj, "scaledDensity") - 1.5).abs() < f32::EPSILON);
    assert!((float_field(&dm_cls, &dm_obj, "xdpi") - 240.0).abs() < f32::EPSILON);
    assert!((float_field(&dm_cls, &dm_obj, "ydpi") - 240.0).abs() < f32::EPSILON);

    let cfg_obj = handles.configuration.as_object(&env).unwrap();
    let cfg_cls = env.find_class("android/content/res/Configuration").unwrap();
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "orientation"), 1);
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "densityDpi"), 240);
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "screenWidthDp"), 600);
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "screenHeightDp"), 1000);

    let dp_obj = handles.device_params.as_object(&env).unwrap();
    let dp_cls = env
        .find_class("com/roblox/engine/jni/model/DeviceParams")
        .unwrap();
    assert_eq!(
        int_field(&dp_cls, &dp_obj, "displayPhysicalWidthPixels"),
        900
    );
    assert_eq!(
        int_field(&dp_cls, &dp_obj, "displayPhysicalHeightPixels"),
        1500
    );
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
    assert!((float_field(&pp_cls, &pp_obj, "dpiScale") - 1.5).abs() < f32::EPSILON);
}
