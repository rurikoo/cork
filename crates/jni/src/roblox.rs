use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use usagi::{Env, Error, GlobalRef, Value, Vm};

use crate::metrics::WindowMetrics;

/// configuration for the roblox's JNI environment
#[derive(Debug, Clone)]
pub struct RobloxConfig {
    pub files_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub external_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub base_url: String,
    pub roblox_version: String,
    pub package_name: String,
    pub abi: String,
    pub metrics: Arc<WindowMetrics>,
}

/// global JNI object whose handles representing the fake host objects
pub struct RobloxHandles {
    pub application: GlobalRef,
    pub activity: GlobalRef,
    pub asset_manager: GlobalRef,
    pub configuration: GlobalRef,
    pub surface: GlobalRef,
    pub native_helper: GlobalRef,
    pub local_storage_manager: GlobalRef,
    pub device_params: GlobalRef,
    pub device_static_params: GlobalRef,
    pub platform_params: GlobalRef,
    pub init_params: GlobalRef,
    pub bootstrap_requested: Arc<Mutex<bool>>,
}

struct FileData {
    path: String,
}

fn register_file_class(env: &Env<'_>) -> Result<(), Error> {
    let cls = env.define_class("java/io/File")?;
    let cls_global = cls.to_global();
    cls.register_constructor("(Ljava/lang/String;)V", move |env, args| match args {
        [Value::String(s)] => {
            let path = s.to_string_lossy()?;
            let c = cls_global.as_class(env)?;
            env.new_object_with_data(&c, FileData { path })
        }
        _ => Err(Error::new("File.<init>", "expected String")),
    })?;
    cls.register_method("getAbsolutePath", "()Ljava/lang/String;", |env, this, _| {
        let p = this
            .downcast_ref::<FileData>()
            .map_or("/", |d| d.path.as_str());
        Ok(Value::String(env.new_string(p)?))
    })?;
    cls.register_method("getPath", "()Ljava/lang/String;", |env, this, _| {
        let p = this
            .downcast_ref::<FileData>()
            .map_or("/", |d| d.path.as_str());
        Ok(Value::String(env.new_string(p)?))
    })?;
    Ok(())
}

/// register the baseline roblox's JNI classes on JVM and allocate host objects
pub fn setup_roblox_jni(vm: &Vm, cfg: &RobloxConfig) -> Result<RobloxHandles, Error> {
    let env = vm.env()?;
    let bootstrap_requested = Arc::new(Mutex::new(false));

    // java/lang basics + ClassLoader
    let obj_cls = env.define_class("java/lang/Object")?;
    obj_cls.register_method("toString", "()Ljava/lang/String;", |env, _, _| {
        Ok(Value::String(env.new_string("java.lang.Object")?))
    })?;

    let cl_cls = env.define_class("java/lang/ClassLoader")?;
    for method in ["loadClass", "findClass"] {
        cl_cls.register_method(
            method,
            "(Ljava/lang/String;)Ljava/lang/Class;",
            |env, _, args| match args {
                [Value::String(s)] => {
                    let name = s.to_string_lossy()?.replace('.', "/");
                    Ok(Value::Class(env.find_class(&name)?))
                }
                _ => Ok(Value::Null),
            },
        )?;
    }
    let class_loader = env.alloc_object(&cl_cls)?.into_global();

    let class_cls = env.define_class("java/lang/Class")?;
    let cl_for_class = class_loader.clone();
    class_cls.register_method(
        "getClassLoader",
        "()Ljava/lang/ClassLoader;",
        move |env, _, _| Ok(Value::Object(cl_for_class.as_object(env)?)),
    )?;

    register_file_class(&env)?;
    let file_cls = env.find_class("java/io/File")?;

    let files_file = env
        .new_object_with_data(
            &file_cls,
            FileData {
                path: cfg.files_dir.to_string_lossy().into_owned(),
            },
        )?
        .into_global();
    let cache_file = env
        .new_object_with_data(
            &file_cls,
            FileData {
                path: cfg.cache_dir.to_string_lossy().into_owned(),
            },
        )?
        .into_global();
    let external_file = env
        .new_object_with_data(
            &file_cls,
            FileData {
                path: cfg.external_dir.to_string_lossy().into_owned(),
            },
        )?
        .into_global();

    // android/os/Build & android/os/Build$VERSION
    let build = env.define_class("android/os/Build")?;
    for (field, val) in [
        ("MODEL", "Pixel 9a"),
        ("MANUFACTURER", "Google"),
        ("BRAND", "google"),
        ("DEVICE", "tegu"),
        ("PRODUCT", "tegu"),
        ("HARDWARE", "tegu"),
        ("BOARD", "tegu"),
        (
            "FINGERPRINT",
            "google/tegu/tegu:15/AP4A.250205.002/12821495:user/release-keys",
        ),
        ("CPU_ABI2", ""),
        ("SOC_MODEL", "Tensor G4"),
    ] {
        build.register_static_field_getter(field, "Ljava/lang/String;", move |env| {
            Ok(Value::String(env.new_string(val)?))
        })?;
    }
    let cpu_abi = cfg.abi.clone();
    build.register_static_field_getter("CPU_ABI", "Ljava/lang/String;", move |env| {
        Ok(Value::String(env.new_string(&cpu_abi)?))
    })?;
    let supported_abi = cfg.abi.clone();
    build.register_static_field_getter("SUPPORTED_ABIS", "[Ljava/lang/String;", move |env| {
        let str_cls = env.find_class("java/lang/String")?;
        let abi = env.new_string(&supported_abi)?;
        let arr = env.new_object_array(1, &str_cls, Some(abi.as_object()))?;
        Ok(Value::Array(arr))
    })?;

    let build_ver = env.define_class("android/os/Build$VERSION")?;
    build_ver.register_static_field_getter("SDK_INT", "I", |_| Ok(Value::Int(35)))?;
    build_ver.register_static_field_getter("RELEASE", "Ljava/lang/String;", |env| {
        Ok(Value::String(env.new_string("15")?))
    })?;

    // java/util/Locale & android/os/LocaleList
    let locale_cls = env.define_class("java/util/Locale")?;
    locale_cls.register_method("getLanguage", "()Ljava/lang/String;", |env, _, _| {
        Ok(Value::String(env.new_string("en")?))
    })?;
    locale_cls.register_method("getCountry", "()Ljava/lang/String;", |env, _, _| {
        Ok(Value::String(env.new_string("US")?))
    })?;
    locale_cls.register_method("getScript", "()Ljava/lang/String;", |env, _, _| {
        Ok(Value::String(env.new_string("")?))
    })?;
    locale_cls.register_method("getVariant", "()Ljava/lang/String;", |env, _, _| {
        Ok(Value::String(env.new_string("")?))
    })?;
    let default_locale = env.alloc_object(&locale_cls)?.into_global();

    let locale_list_cls = env.define_class("android/os/LocaleList")?;
    locale_list_cls.register_method("size", "()I", |_, _, _| Ok(Value::Int(1)))?;
    let loc_ref = default_locale.clone();
    locale_list_cls.register_method("get", "(I)Ljava/util/Locale;", move |env, _, _| {
        Ok(Value::Object(loc_ref.as_object(env)?))
    })?;
    let locale_list = env.alloc_object(&locale_list_cls)?.into_global();

    // android/graphics/Point & android/util/DisplayMetrics
    let point_cls = env.define_class("android/graphics/Point")?;
    point_cls.register_field_getter("x", "I", |_, _| Ok(Value::Int(320)))?;
    point_cls.register_field_getter("y", "I", |_, _| Ok(Value::Int(180)))?;
    let viewport_mm_point = env.alloc_object(&point_cls)?.into_global();

    let dm_cls = env.define_class("android/util/DisplayMetrics")?;
    let m = Arc::clone(&cfg.metrics);
    dm_cls.register_field_getter("density", "F", move |_, _| {
        Ok(Value::Float(m.snapshot().dpi_scale))
    })?;
    let m = Arc::clone(&cfg.metrics);
    dm_cls.register_field_getter("scaledDensity", "F", move |_, _| {
        Ok(Value::Float(m.snapshot().dpi_scale))
    })?;
    let m = Arc::clone(&cfg.metrics);
    dm_cls.register_field_getter("densityDpi", "I", move |_, _| {
        Ok(Value::Int(m.snapshot().density_dpi()))
    })?;
    let m = Arc::clone(&cfg.metrics);
    dm_cls.register_field_getter("widthPixels", "I", move |_, _| {
        Ok(Value::Int(m.snapshot().width))
    })?;
    let m = Arc::clone(&cfg.metrics);
    dm_cls.register_field_getter("heightPixels", "I", move |_, _| {
        Ok(Value::Int(m.snapshot().height))
    })?;
    let m = Arc::clone(&cfg.metrics);
    dm_cls.register_field_getter("xdpi", "F", move |_, _| {
        Ok(Value::Float(m.snapshot().xdpi()))
    })?;
    let m = Arc::clone(&cfg.metrics);
    dm_cls.register_field_getter("ydpi", "F", move |_, _| {
        Ok(Value::Float(m.snapshot().ydpi()))
    })?;
    let display_metrics = env.alloc_object(&dm_cls)?.into_global();

    // AssetManager, Configuration, Resources, Surface
    let asset_mgr_cls = env.define_class("android/content/res/AssetManager")?;
    let asset_manager = env.alloc_object(&asset_mgr_cls)?.into_global();

    let config_cls = env.define_class("android/content/res/Configuration")?;
    let m = Arc::clone(&cfg.metrics);
    config_cls.register_field_getter("orientation", "I", move |_, _| {
        Ok(Value::Int(m.snapshot().orientation()))
    })?;
    let m = Arc::clone(&cfg.metrics);
    config_cls.register_field_getter("densityDpi", "I", move |_, _| {
        Ok(Value::Int(m.snapshot().density_dpi()))
    })?;
    let m = Arc::clone(&cfg.metrics);
    config_cls.register_field_getter("screenWidthDp", "I", move |_, _| {
        Ok(Value::Int(m.snapshot().screen_width_dp()))
    })?;
    let m = Arc::clone(&cfg.metrics);
    config_cls.register_field_getter("screenHeightDp", "I", move |_, _| {
        Ok(Value::Int(m.snapshot().screen_height_dp()))
    })?;
    config_cls.register_field_getter("fontScale", "F", |_, _| Ok(Value::Float(1.0)))?;
    let ll_ref = locale_list.clone();
    config_cls.register_method(
        "getLocales",
        "()Landroid/os/LocaleList;",
        move |env, _, _| Ok(Value::Object(ll_ref.as_object(env)?)),
    )?;
    let configuration = env.alloc_object(&config_cls)?.into_global();

    let res_cls = env.define_class("android/content/res/Resources")?;
    let cfg_ref = configuration.clone();
    res_cls.register_method(
        "getConfiguration",
        "()Landroid/content/res/Configuration;",
        move |env, _, _| Ok(Value::Object(cfg_ref.as_object(env)?)),
    )?;
    let dm_ref = display_metrics.clone();
    res_cls.register_method(
        "getDisplayMetrics",
        "()Landroid/util/DisplayMetrics;",
        move |env, _, _| Ok(Value::Object(dm_ref.as_object(env)?)),
    )?;
    let resources = env.alloc_object(&res_cls)?.into_global();

    let surface_cls = env.define_class("android/view/Surface")?;
    let surface = env.alloc_object(&surface_cls)?.into_global();

    // Context -> ContextWrapper -> Application / Activity
    let ctx_cls = env.define_class("android/content/Context")?;
    let pkg = cfg.package_name.clone();
    ctx_cls.register_method(
        "getPackageName",
        "()Ljava/lang/String;",
        move |env, _, _| Ok(Value::String(env.new_string(&pkg)?)),
    )?;
    let am_ref = asset_manager.clone();
    ctx_cls.register_method(
        "getAssets",
        "()Landroid/content/res/AssetManager;",
        move |env, _, _| Ok(Value::Object(am_ref.as_object(env)?)),
    )?;
    let res_ref = resources.clone();
    ctx_cls.register_method(
        "getResources",
        "()Landroid/content/res/Resources;",
        move |env, _, _| Ok(Value::Object(res_ref.as_object(env)?)),
    )?;
    let files_ref = files_file.clone();
    ctx_cls.register_method("getFilesDir", "()Ljava/io/File;", move |env, _, _| {
        Ok(Value::Object(files_ref.as_object(env)?))
    })?;
    let cache_ref = cache_file.clone();
    ctx_cls.register_method("getCacheDir", "()Ljava/io/File;", move |env, _, _| {
        Ok(Value::Object(cache_ref.as_object(env)?))
    })?;
    let ext_ref = external_file.clone();
    ctx_cls.register_method(
        "getExternalFilesDir",
        "(Ljava/lang/String;)Ljava/io/File;",
        move |env, _, _| Ok(Value::Object(ext_ref.as_object(env)?)),
    )?;
    let cl_ref = class_loader.clone();
    ctx_cls.register_method(
        "getClassLoader",
        "()Ljava/lang/ClassLoader;",
        move |env, _, _| Ok(Value::Object(cl_ref.as_object(env)?)),
    )?;

    let app_cls = env.define_class("android/app/Application")?;
    app_cls.set_superclass(&ctx_cls)?;
    let rbx_app_cls = env.define_class("com/roblox/client/RobloxApplication")?;
    rbx_app_cls.set_superclass(&app_cls)?;
    let application = env.alloc_object(&rbx_app_cls)?.into_global();

    let app_ref = application.clone();
    ctx_cls.register_method(
        "getApplicationContext",
        "()Landroid/content/Context;",
        move |env, _, _| Ok(Value::Object(app_ref.as_object(env)?)),
    )?;
    let app_ref2 = application.clone();
    rbx_app_cls.register_static_method("f", "()Landroid/content/Context;", move |env, _| {
        Ok(Value::Object(app_ref2.as_object(env)?))
    })?;

    // LocalStorageManager
    let lsm_cls = env.define_class("com/roblox/client/LocalStorageManager")?;
    lsm_cls.register_method("getAllocatableBytes", "()J", |_, _, _| {
        Ok(Value::Long(8 * 1024 * 1024 * 1024))
    })?;
    let local_storage_manager = env.alloc_object(&lsm_cls)?.into_global();

    // DeviceStaticParams
    let dsp_cls = env.define_class("com/roblox/engine/jni/model/DeviceStaticParams")?;
    let ver = cfg.roblox_version.clone();
    dsp_cls.register_field_getter("appBuildVariant", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("googleProdRelease")?))
    })?;
    dsp_cls.register_field_getter("appVersion", "Ljava/lang/String;", move |env, _| {
        Ok(Value::String(env.new_string(&ver)?))
    })?;
    let cpu_64 = matches!(cfg.abi.as_str(), "arm64-v8a" | "x86_64");
    dsp_cls.register_field_getter("cpu64Bit", "Z", move |_, _| Ok(Value::Boolean(cpu_64)))?;
    dsp_cls.register_field_getter("deviceName", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("Pixel 9a")?))
    })?;
    dsp_cls.register_field_getter("deviceSku", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("tegu")?))
    })?;
    dsp_cls.register_field_getter("manufacturer", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("Google")?))
    })?;
    dsp_cls.register_field_getter("osVersion", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("15")?))
    })?;
    dsp_cls.register_field_getter("socModel", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("Tensor G4")?))
    })?;
    let device_static_params = env.alloc_object(&dsp_cls)?.into_global();

    // DeviceParams
    let dp_cls = env.define_class("com/roblox/engine/jni/model/DeviceParams")?;
    let ver = cfg.roblox_version.clone();
    dp_cls.register_field_getter("appBuildVariant", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("googleProdRelease")?))
    })?;
    dp_cls.register_field_getter("appVersion", "Ljava/lang/String;", move |env, _| {
        Ok(Value::String(env.new_string(&ver)?))
    })?;
    dp_cls.register_field_getter("country", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("US")?))
    })?;
    dp_cls.register_field_getter("cpu64Bit", "Z", move |_, _| Ok(Value::Boolean(cpu_64)))?;
    dp_cls.register_field_getter("deviceName", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("Pixel 9a")?))
    })?;
    dp_cls.register_field_getter("deviceSku", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("tegu")?))
    })?;
    dp_cls.register_field_getter("deviceTotalMemoryMB", "I", |_, _| Ok(Value::Int(8192)))?;
    let m = Arc::clone(&cfg.metrics);
    dp_cls.register_field_getter("displayPhysicalHeightPixels", "I", move |_, _| {
        Ok(Value::Int(m.snapshot().height))
    })?;
    let m = Arc::clone(&cfg.metrics);
    dp_cls.register_field_getter("displayPhysicalWidthPixels", "I", move |_, _| {
        Ok(Value::Int(m.snapshot().width))
    })?;
    let m = Arc::clone(&cfg.metrics);
    dp_cls.register_field_getter("displayResolution", "Ljava/lang/String;", move |env, _| {
        let s = m.snapshot();
        Ok(Value::String(
            env.new_string(&format!("{}x{}", s.width, s.height))?,
        ))
    })?;
    dp_cls.register_field_getter("isChrome", "Z", |_, _| Ok(Value::Boolean(false)))?;
    dp_cls.register_field_getter("isLowRamDevice", "Z", |_, _| Ok(Value::Boolean(false)))?;
    dp_cls.register_field_getter("largeMemoryClass", "I", |_, _| Ok(Value::Int(512)))?;
    dp_cls.register_field_getter("lowMemoryKillerBackgroundAppThreshold", "J", |_, _| {
        Ok(Value::Long(0))
    })?;
    dp_cls.register_field_getter("lowMemoryKillerForegroundAppThreshold", "J", |_, _| {
        Ok(Value::Long(0))
    })?;
    dp_cls.register_field_getter("manufacturer", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("Google")?))
    })?;
    dp_cls.register_field_getter("memoryClass", "I", |_, _| Ok(Value::Int(256)))?;
    dp_cls.register_field_getter("networkType", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("WIFI")?))
    })?;
    dp_cls.register_field_getter("osVersion", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("15")?))
    })?;
    dp_cls.register_field_getter("socModel", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("Tensor G4")?))
    })?;
    dp_cls.register_field_getter("testDeviceName", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("")?))
    })?;
    let device_params = env.alloc_object(&dp_cls)?.into_global();

    // PlatformParams
    let pp_cls = env.define_class("com/roblox/engine/jni/model/PlatformParams")?;
    let assets_str = cfg
        .assets_dir
        .join("content")
        .to_string_lossy()
        .into_owned();
    pp_cls.register_field_getter("assetFolderPath", "Ljava/lang/String;", move |env, _| {
        Ok(Value::String(env.new_string(&assets_str)?))
    })?;
    let m = Arc::clone(&cfg.metrics);
    pp_cls.register_field_getter("dpiScale", "F", move |_, _| {
        Ok(Value::Float(m.snapshot().dpi_scale))
    })?;
    pp_cls.register_field_getter("isKeyboardDevice", "Z", |_, _| Ok(Value::Boolean(true)))?;
    pp_cls.register_field_getter("isMouseDevice", "Z", |_, _| Ok(Value::Boolean(true)))?;
    pp_cls.register_field_getter("isTouchDevice", "Z", |_, _| Ok(Value::Boolean(false)))?;
    pp_cls.register_field_getter("viewportHeightMm", "I", |_, _| Ok(Value::Int(180)))?;
    pp_cls.register_field_getter("viewportWidthMm", "I", |_, _| Ok(Value::Int(320)))?;
    let platform_params = env.alloc_object(&pp_cls)?.into_global();

    // NativeGLJavaInterface
    let gl_java_cls = env.define_class("com/roblox/engine/jni/NativeGLJavaInterface")?;
    let dsp_ref = device_static_params.clone();
    gl_java_cls.register_static_method(
        "getDeviceStaticParams",
        "()Lcom/roblox/engine/jni/model/DeviceStaticParams;",
        move |env, _| Ok(Value::Object(dsp_ref.as_object(env)?)),
    )?;
    gl_java_cls.register_static_method(
        "onAppBridgeNotification",
        "(Ljava/lang/String;Ljava/lang/String;)V",
        |_, args| {
            let k = match args.first() {
                Some(Value::String(s)) => s.to_string_lossy().unwrap_or_default(),
                _ => String::new(),
            };
            let v = match args.get(1) {
                Some(Value::String(s)) => s.to_string_lossy().unwrap_or_default(),
                _ => String::new(),
            };
            eprintln!("[jni] onAppBridgeNotification({k}, {v})");
            Ok(Value::Void)
        },
    )?;
    gl_java_cls.register_static_method(
        "onDataModelNotificationCallback",
        "(Ljava/lang/String;Ljava/lang/String;)V",
        |_, args| {
            let k = match args.first() {
                Some(Value::String(s)) => s.to_string_lossy().unwrap_or_default(),
                _ => String::new(),
            };
            let v = match args.get(1) {
                Some(Value::String(s)) => s.to_string_lossy().unwrap_or_default(),
                _ => String::new(),
            };
            eprintln!("[jni] onDataModelNotificationCallback({k}, {v})");
            Ok(Value::Void)
        },
    )?;

    // NativeHelper
    let helper_cls = env.define_class("com/roblox/client/startup/NativeHelper")?;
    helper_cls.register_method(
        "gameActivity_getShellFlagKeys",
        "()[Ljava/lang/String;",
        |env, _, _| {
            let str_cls = env.find_class("java/lang/String")?;
            let arr = env.new_object_array(0, &str_cls, None)?;
            Ok(Value::Array(arr))
        },
    )?;
    helper_cls.register_method(
        "gameActivity_onFlagsLoaded",
        "(Ljava/nio/ByteBuffer;)V",
        |_, _, _| {
            eprintln!("[jni] NativeHelper.gameActivity_onFlagsLoaded");
            Ok(Value::Void)
        },
    )?;
    helper_cls.register_method("gameActivity_onFlagsFailed", "()V", |_, _, _| {
        eprintln!("[jni] NativeHelper.gameActivity_onFlagsFailed");
        Ok(Value::Void)
    })?;
    helper_cls.register_method("gameActivity_onEngineInitialized", "()V", |_, _, _| {
        eprintln!("[jni] NativeHelper.gameActivity_onEngineInitialized");
        Ok(Value::Void)
    })?;
    helper_cls.register_method("gameActivity_onHomePageLoaded", "()V", |_, _, _| {
        eprintln!("[jni] NativeHelper.gameActivity_onHomePageLoaded");
        Ok(Value::Void)
    })?;
    helper_cls.register_method("gameActivity_onHomePageInteractive", "()V", |_, _, _| {
        eprintln!("[jni] NativeHelper.gameActivity_onHomePageInteractive");
        Ok(Value::Void)
    })?;
    helper_cls.register_method(
        "gameActivity_onAppReady",
        "(Ljava/lang/String;)V",
        |_, _, _| {
            eprintln!("[jni] NativeHelper.gameActivity_onAppReady");
            Ok(Value::Void)
        },
    )?;
    helper_cls.register_method("gameActivity_setBrowserTrackerId", "(J)V", |_, _, args| {
        eprintln!("[jni] NativeHelper.gameActivity_setBrowserTrackerId({args:?})");
        Ok(Value::Void)
    })?;
    helper_cls.register_method(
        "gameActivity_setAppUpgradeStatus",
        "(IILjava/lang/String;Ljava/lang/String;)V",
        |_, _, _| Ok(Value::Void),
    )?;
    let native_helper = env.alloc_object(&helper_cls)?.into_global();

    // DeviceUtils & OtaConfigHandler
    let device_utils_cls = env.define_class("com/roblox/platform/util/DeviceUtils")?;
    let pt_ref = viewport_mm_point.clone();
    device_utils_cls.register_static_method(
        "getScreenPhysicalSizeInMillimeters",
        "(Landroid/content/Context;)Landroid/graphics/Point;",
        move |env, _| Ok(Value::Object(pt_ref.as_object(env)?)),
    )?;

    let ota_cls = env.define_class("com/roblox/client/scheduledwork/OtaConfigHandler")?;
    ota_cls.register_static_method(
        "onPatchLoadedFromNative",
        "(Ljava/lang/String;JJ)V",
        |_, _| Ok(Value::Void),
    )?;
    ota_cls.register_static_method(
        "saveOtaConfigState",
        "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
        |_, _| Ok(Value::Void),
    )?;
    ota_cls.register_static_method(
        "clearPendingWorkerBlobFromNative",
        "(Ljava/lang/String;)V",
        |_, _| Ok(Value::Void),
    )?;

    // Insets
    let insets_cls = env.define_class("androidx/core/graphics/Insets")?;
    insets_cls.register_field_getter("left", "I", |_, _| Ok(Value::Int(0)))?;
    insets_cls.register_field_getter("right", "I", |_, _| Ok(Value::Int(0)))?;
    insets_cls.register_field_getter("top", "I", |_, _| Ok(Value::Int(0)))?;
    insets_cls.register_field_getter("bottom", "I", |_, _| Ok(Value::Int(0)))?;
    let zero_insets = env.alloc_object(&insets_cls)?.into_global();

    // Activity -> GameActivity -> MainGameActivity
    let act_cls = env.define_class("android/app/Activity")?;
    act_cls.set_superclass(&ctx_cls)?;

    let game_act_cls = env.define_class("com/google/androidgamesdk/GameActivity")?;
    game_act_cls.set_superclass(&act_cls)?;
    game_act_cls.register_method("setWindowFlags", "(II)V", |_, _, _| Ok(Value::Void))?;
    let ins_ref1 = zero_insets.clone();
    game_act_cls.register_method(
        "getWindowInsets",
        "(I)Landroidx/core/graphics/Insets;",
        move |env, _, _| Ok(Value::Object(ins_ref1.as_object(env)?)),
    )?;
    let ins_ref2 = zero_insets.clone();
    game_act_cls.register_method(
        "getWaterfallInsets",
        "()Landroidx/core/graphics/Insets;",
        move |env, _, _| Ok(Value::Object(ins_ref2.as_object(env)?)),
    )?;
    game_act_cls.register_method("setImeEditorInfoFields", "(III)V", |_, _, _| {
        Ok(Value::Void)
    })?;

    let main_act_cls = env.define_class("com/roblox/client/startup/MainGameActivity")?;
    main_act_cls.set_superclass(&game_act_cls)?;
    let nh_ref = native_helper.clone();
    main_act_cls.register_method(
        "getNativeHelper",
        "()Lcom/roblox/client/startup/NativeHelper;",
        move |env, _, _| Ok(Value::Object(nh_ref.as_object(env)?)),
    )?;
    let boot_flag = Arc::clone(&bootstrap_requested);
    main_act_cls.register_method("bootstrapTheApp", "()V", move |_, _, _| {
        eprintln!("[jni] MainGameActivity.bootstrapTheApp() invoked by engine");
        if let Ok(mut guard) = boot_flag.lock() {
            *guard = true;
        }
        Ok(Value::Void)
    })?;
    main_act_cls.register_static_method("getAppUpgradeKey", "()Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("AppAndroidV")?))
    })?;
    main_act_cls.register_method("requestOrientationAsDefault", "()V", |_, _, _| {
        Ok(Value::Void)
    })?;
    main_act_cls.register_method("syncCookiesFromEngine", "()V", |_, _, _| Ok(Value::Void))?;
    let activity = env.alloc_object(&main_act_cls)?.into_global();

    // InitParams
    let init_cls = env.define_class("com/roblox/engine/jni/autovalue/InitParams")?;
    let base_url = cfg.base_url.clone();
    let dp_ref = device_params.clone();
    let pp_ref = platform_params.clone();
    init_cls.register_method("baseURL", "()Ljava/lang/String;", move |env, _, _| {
        Ok(Value::String(env.new_string(&base_url)?))
    })?;
    init_cls.register_method("buildVariant", "()Ljava/lang/String;", |env, _, _| {
        Ok(Value::String(env.new_string("googleProdRelease")?))
    })?;
    init_cls.register_method(
        "deviceParams",
        "()Lcom/roblox/engine/jni/model/DeviceParams;",
        move |env, _, _| Ok(Value::Object(dp_ref.as_object(env)?)),
    )?;
    init_cls.register_method(
        "platformParams",
        "()Lcom/roblox/engine/jni/model/PlatformParams;",
        move |env, _, _| Ok(Value::Object(pp_ref.as_object(env)?)),
    )?;
    let user_agent = format!("Roblox/AndroidApp/{} (Android 15)", cfg.roblox_version);
    init_cls.register_method("userAgent", "()Ljava/lang/String;", move |env, _, _| {
        Ok(Value::String(env.new_string(&user_agent)?))
    })?;
    init_cls.register_method("isTablet", "()Z", |_, _, _| Ok(Value::Boolean(false)))?;
    init_cls.register_method("isPotato", "()Z", |_, _, _| Ok(Value::Boolean(false)))?;
    init_cls.register_method("isVrDevice", "()Z", |_, _, _| Ok(Value::Boolean(false)))?;
    init_cls.register_method("pioneerPlaceId", "()J", |_, _, _| Ok(Value::Long(0)))?;
    init_cls.register_method("vrContext", "()Landroid/app/Activity;", |_, _, _| {
        Ok(Value::Null)
    })?;
    let init_params = env.alloc_object(&init_cls)?.into_global();

    Ok(RobloxHandles {
        application,
        activity,
        asset_manager,
        configuration,
        surface,
        native_helper,
        local_storage_manager,
        device_params,
        device_static_params,
        platform_params,
        init_params,
        bootstrap_requested,
    })
}
