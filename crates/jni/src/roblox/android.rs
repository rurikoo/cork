use std::path::Path;
use std::sync::Arc;

use usagi::{Class, Env, Error, GlobalRef, Object, Value};

use super::RobloxConfig;
use crate::metrics::WindowMetricsSnapshot as Snap;

pub(super) struct AndroidHandles {
    pub asset_manager: GlobalRef,
    pub configuration: GlobalRef,
    pub surface: GlobalRef,
    pub viewport_mm_point: GlobalRef,
    pub zero_insets: GlobalRef,
}

struct FileData {
    path: String,
}

fn string_to_utf8_bytes<'env>(env: &'env Env<'_>, this: &Object<'_>) -> Result<Value<'env>, Error> {
    let text = this.clone().into_string()?.to_string_lossy()?;
    let bytes: Vec<i8> = text.bytes().map(u8::cast_signed).collect();
    Ok(Value::Array(env.new_primitive_array_from_slice(&bytes)?))
}

fn register_string_class(env: &Env<'_>) -> Result<(), Error> {
    let cls = env.define_class("java/lang/String")?;
    cls.register_method("getBytes", "(Ljava/lang/String;)[B", |env, this, _| {
        string_to_utf8_bytes(env, this)
    })?;
    cls.register_method("getBytes", "()[B", |env, this, _| {
        string_to_utf8_bytes(env, this)
    })?;
    Ok(())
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
    for method in ["getAbsolutePath", "getPath"] {
        cls.register_method(method, "()Ljava/lang/String;", |env, this, _| {
            let p = this
                .downcast_ref::<FileData>()
                .map_or("/", |d| d.path.as_str());
            Ok(Value::String(env.new_string(p)?))
        })?;
    }
    Ok(())
}

fn register_obj_method(
    cls: &Class<'_>,
    name: &str,
    sig: &str,
    target: &GlobalRef,
) -> Result<(), Error> {
    let r = target.clone();
    cls.register_method(name, sig, move |env, _, _| {
        Ok(Value::Object(r.as_object(env)?))
    })
}

pub(super) fn register(env: &Env<'_>, cfg: &RobloxConfig) -> Result<AndroidHandles, Error> {
    let obj_cls = env.define_class("java/lang/Object")?;
    obj_cls.register_method("toString", "()Ljava/lang/String;", |env, _, _| {
        Ok(Value::String(env.new_string("java.lang.Object")?))
    })?;
    register_string_class(env)?;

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
    register_obj_method(
        &class_cls,
        "getClassLoader",
        "()Ljava/lang/ClassLoader;",
        &class_loader,
    )?;

    register_file_class(env)?;
    let file_cls = env.find_class("java/io/File")?;
    let new_file = |path: &Path| {
        env.new_object_with_data(
            &file_cls,
            FileData {
                path: path.to_string_lossy().into_owned(),
            },
        )
        .map(Object::into_global)
    };
    let files_file = new_file(&cfg.files_dir)?;
    let cache_file = new_file(&cfg.cache_dir)?;
    let external_file = new_file(&cfg.external_dir)?;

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

    let locale_cls = env.define_class("java/util/Locale")?;
    for (method, val) in [
        ("getLanguage", "en"),
        ("getCountry", "US"),
        ("getScript", ""),
        ("getVariant", ""),
    ] {
        locale_cls.register_method(method, "()Ljava/lang/String;", move |env, _, _| {
            Ok(Value::String(env.new_string(val)?))
        })?;
    }
    let default_locale = env.alloc_object(&locale_cls)?.into_global();

    let locale_list_cls = env.define_class("android/os/LocaleList")?;
    locale_list_cls.register_method("size", "()I", |_, _, _| Ok(Value::Int(1)))?;
    register_obj_method(
        &locale_list_cls,
        "get",
        "(I)Ljava/util/Locale;",
        &default_locale,
    )?;
    let locale_list = env.alloc_object(&locale_list_cls)?.into_global();

    let point_cls = env.define_class("android/graphics/Point")?;
    point_cls.register_field_getter("x", "I", |_, _| Ok(Value::Int(320)))?;
    point_cls.register_field_getter("y", "I", |_, _| Ok(Value::Int(180)))?;
    let viewport_mm_point = env.alloc_object(&point_cls)?.into_global();

    let reg_int = |cls: &Class<'_>, field, get: fn(Snap) -> i32| {
        let m = Arc::clone(&cfg.metrics);
        cls.register_field_getter(field, "I", move |_, _| Ok(Value::Int(get(m.snapshot()))))
    };
    let reg_float = |cls: &Class<'_>, field, get: fn(Snap) -> f32| {
        let m = Arc::clone(&cfg.metrics);
        cls.register_field_getter(field, "F", move |_, _| Ok(Value::Float(get(m.snapshot()))))
    };

    let dm_cls = env.define_class("android/util/DisplayMetrics")?;
    reg_float(&dm_cls, "density", |s| s.dpi_scale)?;
    reg_float(&dm_cls, "scaledDensity", |s| s.dpi_scale)?;
    reg_int(&dm_cls, "densityDpi", Snap::density_dpi)?;
    reg_int(&dm_cls, "widthPixels", |s| s.width)?;
    reg_int(&dm_cls, "heightPixels", |s| s.height)?;
    reg_float(&dm_cls, "xdpi", Snap::xdpi)?;
    reg_float(&dm_cls, "ydpi", Snap::ydpi)?;
    let display_metrics = env.alloc_object(&dm_cls)?.into_global();

    let asset_mgr_cls = env.define_class("android/content/res/AssetManager")?;
    let asset_manager = env.alloc_object(&asset_mgr_cls)?.into_global();

    let config_cls = env.define_class("android/content/res/Configuration")?;
    reg_int(&config_cls, "orientation", Snap::orientation)?;
    reg_int(&config_cls, "densityDpi", Snap::density_dpi)?;
    reg_int(&config_cls, "screenWidthDp", Snap::screen_width_dp)?;
    reg_int(&config_cls, "screenHeightDp", Snap::screen_height_dp)?;
    for (field, val) in [
        ("keyboard", 2),
        ("keyboardHidden", 1),
        ("hardKeyboardHidden", 1),
        ("touchscreen", 1),
        ("navigation", 1),
    ] {
        config_cls.register_field_getter(field, "I", move |_, _| Ok(Value::Int(val)))?;
    }
    config_cls.register_field_getter("fontScale", "F", |_, _| Ok(Value::Float(1.0)))?;
    register_obj_method(
        &config_cls,
        "getLocales",
        "()Landroid/os/LocaleList;",
        &locale_list,
    )?;
    let configuration = env.alloc_object(&config_cls)?.into_global();

    let res_cls = env.define_class("android/content/res/Resources")?;
    register_obj_method(
        &res_cls,
        "getConfiguration",
        "()Landroid/content/res/Configuration;",
        &configuration,
    )?;
    register_obj_method(
        &res_cls,
        "getDisplayMetrics",
        "()Landroid/util/DisplayMetrics;",
        &display_metrics,
    )?;
    let resources = env.alloc_object(&res_cls)?.into_global();

    let surface_cls = env.define_class("android/view/Surface")?;
    let surface = env.alloc_object(&surface_cls)?.into_global();

    let ctx_cls = env.define_class("android/content/Context")?;
    let pkg = cfg.package_name.clone();
    ctx_cls.register_method(
        "getPackageName",
        "()Ljava/lang/String;",
        move |env, _, _| Ok(Value::String(env.new_string(&pkg)?)),
    )?;
    for (method, sig, target) in [
        (
            "getAssets",
            "()Landroid/content/res/AssetManager;",
            &asset_manager,
        ),
        (
            "getResources",
            "()Landroid/content/res/Resources;",
            &resources,
        ),
        ("getFilesDir", "()Ljava/io/File;", &files_file),
        ("getCacheDir", "()Ljava/io/File;", &cache_file),
        (
            "getExternalFilesDir",
            "(Ljava/lang/String;)Ljava/io/File;",
            &external_file,
        ),
        ("getClassLoader", "()Ljava/lang/ClassLoader;", &class_loader),
    ] {
        register_obj_method(&ctx_cls, method, sig, target)?;
    }

    let app_cls = env.define_class("android/app/Application")?;
    app_cls.set_superclass(&ctx_cls)?;

    let insets_cls = env.define_class("androidx/core/graphics/Insets")?;
    for side in ["left", "right", "top", "bottom"] {
        insets_cls.register_field_getter(side, "I", |_, _| Ok(Value::Int(0)))?;
    }
    let zero_insets = env.alloc_object(&insets_cls)?.into_global();

    let act_cls = env.define_class("android/app/Activity")?;
    act_cls.set_superclass(&ctx_cls)?;

    Ok(AndroidHandles {
        asset_manager,
        configuration,
        surface,
        viewport_mm_point,
        zero_insets,
    })
}
