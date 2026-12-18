use std::ptr;

use anyhow::{Result, anyhow};
use jni::roblox::{RobloxConfig, RobloxHandles};
use jni::usagi::{Class, Env, Object};
use jni_sys::{JNIEnv, jbyteArray, jclass, jint, jlong, jobject, jstring};
use linker::AndroidLoader;

use super::lifecycle::{GameActivityFns, GameActivityLifecycle};
use super::{lookup_fn, sync_cacert};

pub(super) struct EngineSettings<'env> {
    pub(super) settings_cls: Class<'env>,
    pub(super) main_act_cls: Class<'env>,
    pub(super) set_device_info: unsafe extern "C" fn(*mut JNIEnv, jclass, jobject),
}

pub(super) struct ActivitySession<'env> {
    pub(super) lifecycle: GameActivityLifecycle,
    _activity: Object<'env>,
    _input_connection: Object<'env>,
    _configuration: Object<'env>,
    _surface: Object<'env>,
}

pub(super) fn init_engine_settings<'env>(
    env: &'env Env<'_>,
    loader: &AndroidLoader,
    lib_idx: usize,
    cfg: &RobloxConfig,
    handles: &RobloxHandles,
    debug: bool,
) -> Result<EngineSettings<'env>> {
    let raw_env: *mut JNIEnv = env.raw_jni_env().as_ptr();

    let asset_mgr_cls = env.find_class("com/roblox/client/JNIAAssetManagerSetup")?;
    let settings_cls = env.find_class("com/roblox/engine/jni/NativeSettingsInterface")?;
    let main_act_cls = env.find_class("com/roblox/client/startup/MainGameActivity")?;

    let asset_mgr = handles.asset_manager.as_object(env)?;
    let lsm_obj = handles.local_storage_manager.as_object(env)?;

    let files_str = env.new_string(&cfg.files_dir.to_string_lossy())?;
    let cache_str = env.new_string(&cfg.cache_dir.to_string_lossy())?;

    for sub in ["content", "ExtraContent", "android"] {
        let _ = std::fs::create_dir_all(cfg.assets_dir.join(sub));
    }
    let cacert_src = cfg.assets_dir.join("ssl").join("cacert.pem");
    let cacert_dst = cfg.files_dir.join("exe").join("ssl").join("cacert.pem");
    sync_cacert(&cacert_src, &cacert_dst);
    let content_dir = cfg.assets_dir.join("content");
    let assets_str = env.new_string(&content_dir.to_string_lossy())?;
    let base_url_str = env.new_string(&cfg.base_url)?;
    let version_str = env.new_string(&cfg.roblox_version)?;
    let channel_str = env.new_string("production")?;
    let exc_file_str =
        env.new_string(&cfg.files_dir.join("exception_reason.txt").to_string_lossy())?;

    if debug {
        println!("[boot] 1/9 JNIAAssetManagerSetup.initNative");
    }
    let init_assets: unsafe extern "C" fn(*mut JNIEnv, jclass, jobject) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_client_JNIAAssetManagerSetup_initNative",
        )?
    };
    unsafe { init_assets(raw_env, asset_mgr_cls.as_raw(), asset_mgr.as_raw()) };

    if debug {
        println!("[boot] 2/9 LocalStorageManager.initStorageManagerNativeV3");
    }
    let init_storage: unsafe extern "C" fn(*mut JNIEnv, jobject, jobject, jstring, jstring) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_client_LocalStorageManager_initStorageManagerNativeV3",
        )?
    };
    unsafe {
        init_storage(
            raw_env,
            lsm_obj.as_raw(),
            asset_mgr.as_raw(),
            files_str.as_raw(),
            cache_str.as_raw(),
        );
    }

    if debug {
        println!("[boot] 3/9 NativeSettingsInterface directories/url/version/fastlog");
    }
    let set_exc: unsafe extern "C" fn(*mut JNIEnv, jclass, jstring) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetExceptionReasonFilename",
        )?
    };
    let set_base_url: unsafe extern "C" fn(*mut JNIEnv, jclass, jstring, jstring) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetBaseUrl",
        )?
    };
    let set_channel: unsafe extern "C" fn(*mut JNIEnv, jclass, jstring) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetRobloxChannel",
        )?
    };
    let set_cache: unsafe extern "C" fn(*mut JNIEnv, jclass, jstring) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetCacheDirectory",
        )?
    };
    let set_files: unsafe extern "C" fn(*mut JNIEnv, jclass, jstring) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetFilesDirectory",
        )?
    };
    let init_fastlog: unsafe extern "C" fn(*mut JNIEnv, jclass) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeInitFastLog",
        )?
    };
    let set_version: unsafe extern "C" fn(*mut JNIEnv, jclass, jstring) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetRobloxVersion",
        )?
    };
    let set_device_info: unsafe extern "C" fn(*mut JNIEnv, jclass, jobject) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetDeviceInfo",
        )?
    };
    let get_arch: unsafe extern "C" fn(*mut JNIEnv, jclass) -> jint = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_engine_jni_NativeSettingsInterface_getRunningArchitecture",
        )?
    };

    unsafe {
        set_exc(raw_env, settings_cls.as_raw(), exc_file_str.as_raw());
        set_base_url(
            raw_env,
            settings_cls.as_raw(),
            base_url_str.as_raw(),
            base_url_str.as_raw(),
        );
        set_channel(raw_env, settings_cls.as_raw(), channel_str.as_raw());
        set_cache(raw_env, settings_cls.as_raw(), cache_str.as_raw());
        set_files(raw_env, settings_cls.as_raw(), files_str.as_raw());
        init_fastlog(raw_env, settings_cls.as_raw());
        set_version(raw_env, settings_cls.as_raw(), version_str.as_raw());
        let arch = get_arch(raw_env, settings_cls.as_raw());
        println!("[boot] NativeSettingsInterface.getRunningArchitecture() = {arch}");
    }
    if let Ok(pass_rr) = unsafe {
        lookup_fn::<unsafe extern "C" fn(*mut JNIEnv, jclass, f32)>(
            loader,
            lib_idx,
            "Java_com_roblox_engine_jni_NativeGLInterface_nativePassCurrentDisplayRefreshRate",
        )
    } && let Ok(gl_iface_cls) = env.find_class("com/roblox/engine/jni/NativeGLInterface")
    {
        unsafe { pass_rr(raw_env, gl_iface_cls.as_raw(), 60.0) };
    }

    if debug {
        println!("[boot] 4/9 MainGameActivity.nativeSetAssetPath");
    }
    let set_asset_path: unsafe extern "C" fn(*mut JNIEnv, jclass, jstring) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_client_startup_MainGameActivity_nativeSetAssetPath",
        )?
    };
    unsafe { set_asset_path(raw_env, main_act_cls.as_raw(), assets_str.as_raw()) };

    Ok(EngineSettings {
        settings_cls,
        main_act_cls,
        set_device_info,
    })
}

pub(super) fn initialize_game_activity<'env>(
    env: &'env Env<'_>,
    loader: &AndroidLoader,
    lib_idx: usize,
    cfg: &RobloxConfig,
    handles: &RobloxHandles,
    debug: bool,
) -> Result<ActivitySession<'env>> {
    let raw_env: *mut JNIEnv = env.raw_jni_env().as_ptr();
    let asset_mgr = handles.asset_manager.as_object(env)?;
    let activity = handles.activity.as_object(env)?;
    let configuration = handles.configuration.as_object(env)?;
    let surface = handles.surface.as_object(env)?;
    let files_str = env.new_string(&cfg.files_dir.to_string_lossy())?;
    let ext_str = env.new_string(&cfg.external_dir.to_string_lossy())?;

    linker::shims::prepare_thread_looper().map_err(|e| anyhow!("{e}"))?;
    if debug {
        println!("[boot] 5/9 GameActivity.initializeNativeCode");
    }
    let init_game_activity: unsafe extern "C" fn(
        *mut JNIEnv,
        jobject,
        jstring,
        jstring,
        jstring,
        jobject,
        jbyteArray,
        jobject,
    ) -> jlong = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_google_androidgamesdk_GameActivity_initializeNativeCode",
        )?
    };
    let handle = unsafe {
        init_game_activity(
            raw_env,
            activity.as_raw(),
            files_str.as_raw(),
            ext_str.as_raw(),
            ext_str.as_raw(),
            asset_mgr.as_raw(),
            ptr::null_mut(),
            configuration.as_raw(),
        )
    };
    println!("[boot] GameActivity.initializeNativeCode -> handle 0x{handle:x}");
    anyhow::ensure!(handle != 0, "GameActivity.initializeNativeCode returned 0");

    let game_act_cls = env.find_class("com/google/androidgamesdk/GameActivity")?;
    let input_connection = handles.input_connection.as_object(env)?;
    if let Ok(ptr) = game_act_cls.native_method_ptr(
        "setInputConnectionNative",
        "(JLcom/google/androidgamesdk/gametextinput/InputConnection;)V",
    ) {
        let set_input_connection: unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jobject) =
            unsafe { super::cast_fn(ptr.as_ptr()) };
        unsafe {
            set_input_connection(
                raw_env,
                activity.as_raw(),
                handle,
                input_connection.as_raw(),
            );
        }
        if debug {
            println!("[boot] GameActivity.setInputConnectionNative wired");
        }
    }
    let lifecycle = GameActivityLifecycle::new(
        raw_env,
        activity.as_raw(),
        surface.as_raw(),
        configuration.as_raw(),
        handle,
        GameActivityFns::resolve(&game_act_cls),
    );

    Ok(ActivitySession {
        lifecycle,
        _activity: activity,
        _input_connection: input_connection,
        _configuration: configuration,
        _surface: surface,
    })
}
