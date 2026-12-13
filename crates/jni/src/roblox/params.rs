use std::sync::Arc;

use usagi::{Env, Error, GlobalRef, Value};

use super::RobloxConfig;

pub(super) struct ParamHandles {
    pub device_static: GlobalRef,
    pub device: GlobalRef,
    pub platform: GlobalRef,
    pub init: GlobalRef,
}

pub(super) fn register(env: &Env<'_>, cfg: &RobloxConfig) -> Result<ParamHandles, Error> {
    let cpu_64 = matches!(cfg.abi.as_str(), "arm64-v8a" | "x86_64");

    let dsp_cls = env.define_class("com/roblox/engine/jni/model/DeviceStaticParams")?;
    let ver = cfg.roblox_version.clone();
    dsp_cls.register_field_getter("appBuildVariant", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("googleProdRelease")?))
    })?;
    dsp_cls.register_field_getter("appVersion", "Ljava/lang/String;", move |env, _| {
        Ok(Value::String(env.new_string(&ver)?))
    })?;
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
        Ok(Value::String(env.new_string("35")?))
    })?;
    dsp_cls.register_field_getter("socModel", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("Tensor G4")?))
    })?;
    let device_static_params = env.alloc_object(&dsp_cls)?.into_global();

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
        Ok(Value::String(env.new_string("35")?))
    })?;
    dp_cls.register_field_getter("socModel", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("Tensor G4")?))
    })?;
    dp_cls.register_field_getter("testDeviceName", "Ljava/lang/String;", |env, _| {
        Ok(Value::String(env.new_string("")?))
    })?;
    let device_params = env.alloc_object(&dp_cls)?.into_global();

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

    Ok(ParamHandles {
        device_static: device_static_params,
        device: device_params,
        platform: platform_params,
        init: init_params,
    })
}
