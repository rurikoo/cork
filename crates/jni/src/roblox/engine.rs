use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use usagi::{Env, Error, GlobalRef, Value};

use super::TextBoxCommand;
use super::android::AndroidHandles;
use super::input;
use super::params::ParamHandles;

pub(super) struct EngineHandles {
    pub application: GlobalRef,
    pub activity: GlobalRef,
    pub input_connection: GlobalRef,
    pub native_helper: GlobalRef,
    pub local_storage_manager: GlobalRef,
}

pub(super) fn register(
    env: &Env<'_>,
    android: &AndroidHandles,
    params: &ParamHandles,
    bootstrap_requested: Arc<Mutex<bool>>,
    textbox_commands: &Arc<Mutex<VecDeque<TextBoxCommand>>>,
    textbox_hide_offset: &Arc<AtomicUsize>,
) -> Result<EngineHandles, Error> {
    let ctx_cls = env.find_class("android/content/Context")?;
    let app_cls = env.find_class("android/app/Application")?;
    let act_cls = env.find_class("android/app/Activity")?;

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

    let lsm_cls = env.define_class("com/roblox/client/LocalStorageManager")?;
    lsm_cls.register_method("getAllocatableBytes", "()J", |_, _, _| {
        Ok(Value::Long(8 * 1024 * 1024 * 1024))
    })?;
    let local_storage_manager = env.alloc_object(&lsm_cls)?.into_global();

    let gl_java_cls = env.define_class("com/roblox/engine/jni/NativeGLJavaInterface")?;
    env.define_class("com/roblox/engine/jni/NativeGLInterface")?;
    env.define_class("com/roblox/engine/jni/NativeInputInterface")?;
    let dsp_ref = params.device_static.clone();
    gl_java_cls.register_static_method(
        "getDeviceStaticParams",
        "()Lcom/roblox/engine/jni/model/DeviceStaticParams;",
        move |env, _| Ok(Value::Object(dsp_ref.as_object(env)?)),
    )?;
    for method in ["onAppBridgeNotification", "onDataModelNotificationCallback"] {
        gl_java_cls.register_static_method(
            method,
            "(Ljava/lang/String;Ljava/lang/String;)V",
            move |_, args| {
                let k = match args.first() {
                    Some(Value::String(s)) => s.to_string_lossy().unwrap_or_default(),
                    _ => String::new(),
                };
                let v = match args.get(1) {
                    Some(Value::String(s)) => s.to_string_lossy().unwrap_or_default(),
                    _ => String::new(),
                };
                eprintln!("[jni] {method}({k}, {v})");
                Ok(Value::Void)
            },
        )?;
    }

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
    for (method, sig) in [
        ("gameActivity_onFlagsLoaded", "(Ljava/nio/ByteBuffer;)V"),
        ("gameActivity_onFlagsFailed", "()V"),
        ("gameActivity_onEngineInitialized", "()V"),
        ("gameActivity_onHomePageLoaded", "()V"),
        ("gameActivity_onHomePageInteractive", "()V"),
        ("gameActivity_onAppReady", "(Ljava/lang/String;)V"),
    ] {
        helper_cls.register_method(method, sig, move |_, _, _| {
            eprintln!("[jni] NativeHelper.{method}");
            Ok(Value::Void)
        })?;
    }
    helper_cls.register_method("gameActivity_setBrowserTrackerId", "(J)V", |_, _, args| {
        eprintln!("[jni] NativeHelper.gameActivity_setBrowserTrackerId({args:?})");
        Ok(Value::Void)
    })?;
    helper_cls.register_method(
        "gameActivity_setAppUpgradeStatus",
        "(IILjava/lang/String;Ljava/lang/String;)V",
        |_, _, _| Ok(Value::Void),
    )?;
    input::register_callbacks(
        &gl_java_cls,
        &helper_cls,
        textbox_commands,
        textbox_hide_offset,
    )?;
    let native_helper = env.alloc_object(&helper_cls)?.into_global();

    let device_utils_cls = env.define_class("com/roblox/platform/util/DeviceUtils")?;
    let pt_ref = android.viewport_mm_point.clone();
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

    let game_act_cls = env.define_class("com/google/androidgamesdk/GameActivity")?;
    game_act_cls.set_superclass(&act_cls)?;
    game_act_cls.register_method("setWindowFlags", "(II)V", |_, _, _| Ok(Value::Void))?;
    let ins_ref1 = android.zero_insets.clone();
    game_act_cls.register_method(
        "getWindowInsets",
        "(I)Landroidx/core/graphics/Insets;",
        move |env, _, _| Ok(Value::Object(ins_ref1.as_object(env)?)),
    )?;
    let ins_ref2 = android.zero_insets.clone();
    game_act_cls.register_method(
        "getWaterfallInsets",
        "()Landroidx/core/graphics/Insets;",
        move |env, _, _| Ok(Value::Object(ins_ref2.as_object(env)?)),
    )?;
    let input_connection = input::register_game_text_input(env, &game_act_cls, textbox_commands)?;

    let main_act_cls = env.define_class("com/roblox/client/startup/MainGameActivity")?;
    main_act_cls.set_superclass(&game_act_cls)?;
    let nh_ref = native_helper.clone();
    main_act_cls.register_method(
        "getNativeHelper",
        "()Lcom/roblox/client/startup/NativeHelper;",
        move |env, _, _| Ok(Value::Object(nh_ref.as_object(env)?)),
    )?;
    let boot_flag = bootstrap_requested;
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

    Ok(EngineHandles {
        application,
        activity,
        input_connection,
        native_helper,
        local_storage_manager,
    })
}
