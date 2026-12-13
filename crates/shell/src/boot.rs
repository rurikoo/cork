#![allow(unsafe_code)]
/// TODO: probably remake this file in future
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use jni::roblox::{RobloxConfig, RobloxHandles, setup_roblox_jni};
use jni_sys::{JNIEnv, jboolean, jbyteArray, jclass, jint, jlong, jobject, jstring};
use linker::AndroidLoader;

/// boot up roblox through `JNI_OnLoad` and initialize everything
pub fn boot_roblox(
    loader: &AndroidLoader,
    roblox_so: &Path,
    cfg: &RobloxConfig,
    run_secs: u64,
    dump_jni: Option<&Path>,
    debug: bool,
) -> Result<()> {
    let run_dur = Duration::from_secs(run_secs.max(1));
    anyhow::ensure!(
        Instant::now().checked_add(run_dur).is_some(),
        "--run-secs {run_secs} exceeds maximum supported duration"
    );

    loader.set_assets_dir(cfg.assets_dir.clone());
    loader.set_abi(cfg.abi.clone());

    let handles = setup_roblox_jni(loader.vm().vm(), cfg)
        .map_err(|e| anyhow!("failed to register Roblox pseudo-JNI classes: {e}"))?;

    let (lib_idx, unresolved) = loader.open_library(roblox_so).map_err(|e| anyhow!("{e}"))?;

    if debug {
        println!("[dbg] melon opened {}", roblox_so.display());
        if !unresolved.is_empty() {
            println!(
                "[dbg] unresolved symbols before dlopen ({}): {:?}",
                unresolved.len(),
                unresolved
            );
        }
    }

    let version = loader
        .call_jni_onload(lib_idx)
        .map_err(|e| anyhow!("JNI_OnLoad failed: {e}"))?;
    println!(
        "[linker] loaded {} (JNI_OnLoad -> 0x{version:x})",
        roblox_so.display()
    );

    if let Err(err) = run_startup_sequence(loader, lib_idx, cfg, &handles, run_secs, debug) {
        eprintln!("[boot] startup sequence stopped with error: {err:#}");
        if let Some(dump_path) = dump_jni {
            let _ = write_jni_dump(loader, dump_path);
        }
        return Err(err);
    }

    if let Some(dump_path) = dump_jni {
        write_jni_dump(loader, dump_path)?;
    }

    Ok(())
}

fn write_jni_dump(loader: &AndroidLoader, path: &Path) -> Result<()> {
    let path_str = path.to_string_lossy();
    loader
        .vm()
        .generate_class_dump(&path_str)
        .map_err(|e| anyhow!("usagi class dump failed: {e}"))?;
    println!("[jni] wrote class dump to {}", path.display());
    Ok(())
}

unsafe fn cast_fn<T: Copy>(raw: *mut c_void) -> T {
    const {
        assert!(
            size_of::<T>() == size_of::<*mut c_void>(),
            "symbol type size mismatch"
        );
    }
    unsafe { ptr::read((&raw const raw).cast::<T>()) }
}

unsafe fn lookup_fn<T: Copy>(loader: &AndroidLoader, lib_idx: usize, name: &str) -> Result<T> {
    let raw = loader
        .get_symbol(lib_idx, name)
        .map_err(|e| anyhow!("{e}"))?;
    Ok(unsafe { cast_fn(raw) })
}

fn sync_cacert(src: &Path, dst: &Path) {
    static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

    let Ok(src_bytes) = std::fs::read(src) else {
        return;
    };
    if std::fs::read(dst).ok().as_deref() == Some(src_bytes.as_slice()) {
        return;
    }
    let Some(parent) = dst.parent() else {
        return;
    };
    if let Err(err) = std::fs::create_dir_all(parent) {
        eprintln!("[boot] failed to create {}: {err}", parent.display());
        return;
    }

    let mut staged = None;
    for _ in 0..64 {
        let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".cacert.pem.tmp.{}.{seq}", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                staged = Some((candidate, file));
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => {
                eprintln!(
                    "[boot] failed to create staging file {}: {err}",
                    candidate.display()
                );
                return;
            }
        }
    }
    let Some((tmp, mut file)) = staged else {
        eprintln!(
            "[boot] failed to allocate staging file in {}",
            parent.display()
        );
        return;
    };

    let res = file.write_all(&src_bytes).and_then(|()| {
        drop(file);
        std::fs::rename(&tmp, dst)
    });
    if let Err(err) = res {
        let _ = std::fs::remove_file(&tmp);
        eprintln!(
            "[boot] failed to copy {} to {}: {err}",
            src.display(),
            dst.display()
        );
    }
}

fn run_startup_sequence(
    loader: &AndroidLoader,
    lib_idx: usize,
    cfg: &RobloxConfig,
    handles: &RobloxHandles,
    run_secs: u64,
    debug: bool,
) -> Result<()> {
    let env = loader
        .vm()
        .env()
        .map_err(|e| anyhow!("failed to get usagi Env: {e}"))?;
    let raw_env: *mut JNIEnv = env.raw_jni_env().as_ptr();

    let asset_mgr_cls = env.find_class("com/roblox/client/JNIAAssetManagerSetup")?;
    let settings_cls = env.find_class("com/roblox/engine/jni/NativeSettingsInterface")?;
    let main_act_cls = env.find_class("com/roblox/client/startup/MainGameActivity")?;

    let asset_mgr = handles.asset_manager.as_object(&env)?;
    let lsm_obj = handles.local_storage_manager.as_object(&env)?;
    let activity = handles.activity.as_object(&env)?;
    let configuration = handles.configuration.as_object(&env)?;
    let surface = handles.surface.as_object(&env)?;
    let device_params = handles.device_params.as_object(&env)?;
    let init_params = handles.init_params.as_object(&env)?;

    let files_str = env.new_string(&cfg.files_dir.to_string_lossy())?;
    let cache_str = env.new_string(&cfg.cache_dir.to_string_lossy())?;
    let ext_str = env.new_string(&cfg.external_dir.to_string_lossy())?;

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

    // JNIAAssetManagerSetup.initNative(AssetManager)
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

    // LocalStorageManager.initStorageManagerNativeV3(AssetManager, filesDir, cacheDir)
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

    // NativeSettingsInterface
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

    // MainGameActivity.nativeSetAssetPath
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

    // GameActivity.initializeNativeCode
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

    if let Ok(on_start_ptr) = game_act_cls.native_method_ptr("onStartNative", "(J)V") {
        if debug {
            println!("[boot] 6/9 GameActivity.onStartNative + onResumeNative");
        }
        let on_start: unsafe extern "C" fn(*mut JNIEnv, jobject, jlong) =
            unsafe { cast_fn(on_start_ptr.as_ptr()) };
        unsafe { on_start(raw_env, activity.as_raw(), handle) };
    }
    if let Ok(on_resume_ptr) = game_act_cls.native_method_ptr("onResumeNative", "(J)V") {
        let on_resume: unsafe extern "C" fn(*mut JNIEnv, jobject, jlong) =
            unsafe { cast_fn(on_resume_ptr.as_ptr()) };
        unsafe { on_resume(raw_env, activity.as_raw(), handle) };
    }
    if let Ok(on_focus_ptr) = game_act_cls.native_method_ptr("onWindowFocusChangedNative", "(JZ)V")
    {
        let on_focus: unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jboolean) =
            unsafe { cast_fn(on_focus_ptr.as_ptr()) };
        unsafe { on_focus(raw_env, activity.as_raw(), handle, true) };
    }
    if let Ok(on_surf_ptr) =
        game_act_cls.native_method_ptr("onSurfaceCreatedNative", "(JLandroid/view/Surface;)V")
    {
        if debug {
            println!("[boot] 7/9 GameActivity.onSurfaceCreatedNative + onSurfaceChangedNative");
        }
        let on_surf: unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jobject) =
            unsafe { cast_fn(on_surf_ptr.as_ptr()) };
        unsafe { on_surf(raw_env, activity.as_raw(), handle, surface.as_raw()) };
    }
    if let Ok(on_changed_ptr) =
        game_act_cls.native_method_ptr("onSurfaceChangedNative", "(JLandroid/view/Surface;III)V")
    {
        let on_changed: unsafe extern "C" fn(
            *mut JNIEnv,
            jobject,
            jlong,
            jobject,
            jint,
            jint,
            jint,
        ) = unsafe { cast_fn(on_changed_ptr.as_ptr()) };
        let snap = cfg.metrics.snapshot();
        unsafe {
            on_changed(
                raw_env,
                activity.as_raw(),
                handle,
                surface.as_raw(),
                1,
                snap.width,
                snap.height,
            );
        }
    }

    // wait for bootstrapTheApp() or push InitParams directly
    let set_init_params: unsafe extern "C" fn(*mut JNIEnv, jclass, jobject) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_client_startup_MainGameActivity_nativeAppBridgeSetInitParams",
        )?
    };
    let started = Instant::now();
    let deadline = started
        .checked_add(Duration::from_secs(run_secs.max(1)))
        .ok_or_else(|| anyhow!("--run-secs {run_secs} exceeds maximum supported duration"))?;
    let fallback = Duration::from_secs(run_secs.saturating_sub(1).min(1));
    let mut sent_init = false;
    while Instant::now() < deadline {
        if !sent_init {
            let requested = handles.bootstrap_requested.lock().is_ok_and(|g| *g);
            if requested || started.elapsed() >= fallback {
                if debug {
                    println!(
                        "[boot] 8/9 nativeSetDeviceInfo + nativeAppBridgeSetInitParams (requested={requested})"
                    );
                }
                unsafe {
                    set_device_info(raw_env, settings_cls.as_raw(), device_params.as_raw());
                    set_init_params(raw_env, main_act_cls.as_raw(), init_params.as_raw());
                }
                sent_init = true;
            }
        }
        let remaining_ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(50) as i32;
        linker::shims::poll_thread_looper(remaining_ms.max(1));
    }

    anyhow::ensure!(sent_init, "InitParams were not sent within {run_secs}s");

    if debug {
        let swaps = linker::shims::egl_swap_count();
        println!("[boot] 9/9 headless run window complete ({run_secs}s, eglSwapBuffers={swaps})");
    }

    // keep handle visible to avoid unused warnings if terminateNativeCode isn't called
    let _ = handle as *mut c_void;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_cacert_copies_and_refreshes_on_change() {
        let base = std::env::temp_dir().join(format!("cork_cacert_test_{}", std::process::id()));
        let src = base.join("assets/ssl/cacert.pem");
        let dst = base.join("files/exe/ssl/cacert.pem");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::write(&src, b"cert-v1").unwrap();

        sync_cacert(&src, &dst);
        assert_eq!(std::fs::read(&dst).unwrap(), b"cert-v1");

        std::fs::write(&src, b"cert-v2-updated").unwrap();
        sync_cacert(&src, &dst);
        assert_eq!(std::fs::read(&dst).unwrap(), b"cert-v2-updated");

        let _ = std::fs::remove_dir_all(&base);
    }
}
