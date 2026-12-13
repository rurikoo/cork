#![allow(unsafe_code)]
use std::ffi::{c_int, c_void};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use jni::roblox::{RobloxConfig, RobloxHandles, setup_roblox_jni};
use jni_sys::{JNIEnv, jboolean, jbyteArray, jclass, jint, jlong, jobject, jstring};
use linker::AndroidLoader;
use linker::window::{WaylandWindow, WindowEvent};

const DEFAULT_HEADLESS_RUN_SECS: u64 = 5;
const WAYLAND_LOOPER_IDENT: c_int = 1001;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivityPhase {
    Initialized,
    Started,
    Resumed,
    Terminated,
}

#[derive(Clone, Copy)]
enum SurfaceDestroyedFn {
    WithSurface(unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jobject)),
    HandleOnly(unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)),
}

#[derive(Clone, Copy)]
enum ConfigurationChangedFn {
    WithConfig(unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jobject)),
    HandleOnly(unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)),
}

#[derive(Clone, Copy, Default)]
struct GameActivityFns {
    on_start: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)>,
    on_resume: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)>,
    on_window_focus_changed: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jboolean)>,
    on_surface_created: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jobject)>,
    on_surface_changed:
        Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jobject, jint, jint, jint)>,
    on_configuration_changed: Option<ConfigurationChangedFn>,
    on_surface_destroyed: Option<SurfaceDestroyedFn>,
    on_pause: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)>,
    on_stop: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)>,
    terminate: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)>,
}

impl GameActivityFns {
    fn resolve(game_act_cls: &jni::usagi::Class<'_>) -> Self {
        let lookup = |name: &str, sig: &str| game_act_cls.native_method_ptr(name, sig).ok();

        let on_configuration_changed = lookup(
            "onConfigurationChangedNative",
            "(JLandroid/content/res/Configuration;)V",
        )
        .map(|p| ConfigurationChangedFn::WithConfig(unsafe { cast_fn(p.as_ptr()) }))
        .or_else(|| {
            lookup("onConfigurationChangedNative", "(J)V")
                .map(|p| ConfigurationChangedFn::HandleOnly(unsafe { cast_fn(p.as_ptr()) }))
        });

        let on_surface_destroyed = lookup("onSurfaceDestroyedNative", "(JLandroid/view/Surface;)V")
            .map(|p| SurfaceDestroyedFn::WithSurface(unsafe { cast_fn(p.as_ptr()) }))
            .or_else(|| {
                lookup("onSurfaceDestroyedNative", "(J)V")
                    .map(|p| SurfaceDestroyedFn::HandleOnly(unsafe { cast_fn(p.as_ptr()) }))
            });

        Self {
            on_start: lookup("onStartNative", "(J)V").map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_resume: lookup("onResumeNative", "(J)V").map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_window_focus_changed: lookup("onWindowFocusChangedNative", "(JZ)V")
                .map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_surface_created: lookup("onSurfaceCreatedNative", "(JLandroid/view/Surface;)V")
                .map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_surface_changed: lookup("onSurfaceChangedNative", "(JLandroid/view/Surface;III)V")
                .map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_configuration_changed,
            on_surface_destroyed,
            on_pause: lookup("onPauseNative", "(J)V").map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_stop: lookup("onStopNative", "(J)V").map(|p| unsafe { cast_fn(p.as_ptr()) }),
            terminate: lookup("terminateNativeCode", "(J)V")
                .map(|p| unsafe { cast_fn(p.as_ptr()) }),
        }
    }
}

struct GameActivityLifecycle {
    raw_env: *mut JNIEnv,
    activity: jobject,
    surface: jobject,
    configuration: jobject,
    handle: jlong,
    fns: GameActivityFns,
    phase: ActivityPhase,
    focused: bool,
    surface_created: bool,
}

impl GameActivityLifecycle {
    fn new(
        raw_env: *mut JNIEnv,
        activity: jobject,
        surface: jobject,
        configuration: jobject,
        handle: jlong,
        fns: GameActivityFns,
    ) -> Self {
        Self {
            raw_env,
            activity,
            surface,
            configuration,
            handle,
            fns,
            phase: ActivityPhase::Initialized,
            focused: false,
            surface_created: false,
        }
    }

    fn start_and_present(&mut self, width: i32, height: i32, debug: bool) {
        if self.phase == ActivityPhase::Terminated {
            return;
        }
        if self.phase == ActivityPhase::Initialized {
            if debug {
                println!("[boot] 6/9 GameActivity.onStartNative + onResumeNative");
            }
            if let Some(on_start) = self.fns.on_start {
                unsafe { on_start(self.raw_env, self.activity, self.handle) };
            }
            self.phase = ActivityPhase::Started;
        }
        if self.phase == ActivityPhase::Started {
            if let Some(on_resume) = self.fns.on_resume {
                unsafe { on_resume(self.raw_env, self.activity, self.handle) };
            }
            self.phase = ActivityPhase::Resumed;
        }
        // grant initial focus so the engine renders a first frame and maps the surface
        self.on_focus_changed(true);
        if !self.surface_created {
            if debug {
                println!("[boot] 7/9 GameActivity.onSurfaceCreatedNative + onSurfaceChangedNative");
            }
            if let Some(on_surf) = self.fns.on_surface_created {
                unsafe { on_surf(self.raw_env, self.activity, self.handle, self.surface) };
            }
            self.surface_created = true;
        }
        if let Some(on_changed) = self.fns.on_surface_changed {
            unsafe {
                on_changed(
                    self.raw_env,
                    self.activity,
                    self.handle,
                    self.surface,
                    1,
                    width,
                    height,
                );
            }
        }
    }

    fn on_resize(&mut self, width: i32, height: i32) {
        if self.phase == ActivityPhase::Terminated {
            return;
        }
        if let Some(on_cfg) = self.fns.on_configuration_changed {
            match on_cfg {
                ConfigurationChangedFn::WithConfig(f) => unsafe {
                    f(self.raw_env, self.activity, self.handle, self.configuration);
                },
                ConfigurationChangedFn::HandleOnly(f) => unsafe {
                    f(self.raw_env, self.activity, self.handle);
                },
            }
        }
        if self.surface_created
            && let Some(on_changed) = self.fns.on_surface_changed
        {
            unsafe {
                on_changed(
                    self.raw_env,
                    self.activity,
                    self.handle,
                    self.surface,
                    1,
                    width,
                    height,
                );
            }
        }
    }

    fn on_focus_changed(&mut self, focused: bool) {
        if self.phase == ActivityPhase::Terminated || self.focused == focused {
            return;
        }
        self.focused = focused;
        if let Some(on_focus) = self.fns.on_window_focus_changed {
            unsafe { on_focus(self.raw_env, self.activity, self.handle, focused) };
        }
    }

    fn shutdown(&mut self, debug: bool) {
        if self.phase == ActivityPhase::Terminated {
            return;
        }
        if debug {
            println!("[boot] shutting down GameActivity lifecycle");
        }
        self.on_focus_changed(false);
        if self.surface_created {
            self.surface_created = false;
            if let Some(on_destroyed) = self.fns.on_surface_destroyed {
                match on_destroyed {
                    SurfaceDestroyedFn::WithSurface(f) => unsafe {
                        f(self.raw_env, self.activity, self.handle, self.surface);
                    },
                    SurfaceDestroyedFn::HandleOnly(f) => unsafe {
                        f(self.raw_env, self.activity, self.handle);
                    },
                }
            }
        }
        if self.phase == ActivityPhase::Resumed {
            if let Some(on_pause) = self.fns.on_pause {
                unsafe { on_pause(self.raw_env, self.activity, self.handle) };
            }
            self.phase = ActivityPhase::Started;
        }
        if self.phase == ActivityPhase::Started {
            if let Some(on_stop) = self.fns.on_stop {
                unsafe { on_stop(self.raw_env, self.activity, self.handle) };
            }
            self.phase = ActivityPhase::Initialized;
        }
        if let Some(terminate) = self.fns.terminate {
            unsafe { terminate(self.raw_env, self.activity, self.handle) };
        }
        self.phase = ActivityPhase::Terminated;
    }
}

impl Drop for GameActivityLifecycle {
    fn drop(&mut self) {
        self.shutdown(false);
    }
}

unsafe extern "C" fn mark_wayland_ready(_fd: c_int, _events: c_int, data: *mut c_void) -> c_int {
    if !data.is_null() {
        unsafe { &*data.cast::<AtomicBool>() }.store(true, Ordering::Release);
    }
    1
}

struct LooperFdGuard<'a> {
    fd: c_int,
    _ready: &'a AtomicBool,
}

impl<'a> LooperFdGuard<'a> {
    fn attach(fd: c_int, ready: &'a AtomicBool) -> Result<Self> {
        unsafe {
            linker::shims::add_thread_looper_fd(
                fd,
                WAYLAND_LOOPER_IDENT,
                linker::shims::ALOOPER_EVENT_INPUT,
                Some(mark_wayland_ready),
                (&raw const *ready).cast_mut().cast(),
            )
        }
        .map_err(|e| anyhow!("{e}"))?;
        Ok(Self { fd, _ready: ready })
    }
}

impl Drop for LooperFdGuard<'_> {
    fn drop(&mut self) {
        linker::shims::remove_thread_looper_fd(self.fd);
    }
}

/// boot up roblox through `JNI_OnLoad` and initialize everything
pub fn boot_roblox(
    loader: &AndroidLoader,
    roblox_so: &Path,
    cfg: &RobloxConfig,
    window: Option<&mut WaylandWindow>,
    run_secs: Option<u64>,
    dump_jni: Option<&Path>,
    debug: bool,
) -> Result<()> {
    let effective_run_secs = match (&window, run_secs) {
        (None, None) => Some(DEFAULT_HEADLESS_RUN_SECS),
        (_, secs) => secs,
    };
    if let Some(secs) = effective_run_secs {
        let run_dur = Duration::from_secs(secs.max(1));
        anyhow::ensure!(
            Instant::now().checked_add(run_dur).is_some(),
            "--run-secs {secs} exceeds maximum supported duration"
        );
    }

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

    if let Err(err) = run_startup_sequence(
        loader,
        lib_idx,
        cfg,
        &handles,
        window,
        effective_run_secs,
        debug,
    ) {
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
    window: Option<&mut WaylandWindow>,
    run_secs: Option<u64>,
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
    let mut lifecycle = GameActivityLifecycle::new(
        raw_env,
        activity.as_raw(),
        surface.as_raw(),
        configuration.as_raw(),
        handle,
        GameActivityFns::resolve(&game_act_cls),
    );

    let snap = cfg.metrics.snapshot();
    lifecycle.start_and_present(snap.width, snap.height, debug);

    // wait for bootstrapTheApp() or push InitParams directly
    let set_init_params: unsafe extern "C" fn(*mut JNIEnv, jclass, jobject) = unsafe {
        lookup_fn(
            loader,
            lib_idx,
            "Java_com_roblox_client_startup_MainGameActivity_nativeAppBridgeSetInitParams",
        )?
    };

    let push_init = |requested: bool| {
        if debug {
            println!(
                "[boot] 8/9 nativeSetDeviceInfo + nativeAppBridgeSetInitParams (requested={requested})"
            );
        }
        unsafe {
            set_device_info(raw_env, settings_cls.as_raw(), device_params.as_raw());
            set_init_params(raw_env, main_act_cls.as_raw(), init_params.as_raw());
        }
    };

    let started = Instant::now();
    let deadline = run_secs
        .map(|secs| {
            started
                .checked_add(Duration::from_secs(secs.max(1)))
                .ok_or_else(|| anyhow!("--run-secs {secs} exceeds maximum supported duration"))
        })
        .transpose()?;
    let fallback = match run_secs {
        Some(secs) => Duration::from_secs(secs.saturating_sub(1).min(1)),
        None => Duration::from_secs(1),
    };
    let mut sent_init = false;

    if let Some(window) = window {
        let wl_ready = AtomicBool::new(false);
        let wl_fd_guard = LooperFdGuard::attach(window.fd(), &wl_ready)?;
        let mut close_requested = false;
        let mut disconnected = false;

        loop {
            if deadline.is_some_and(|dl| Instant::now() >= dl) {
                break;
            }
            for event in window.dispatch_pending().map_err(|e| anyhow!("{e}"))? {
                match event {
                    WindowEvent::Resized { width, height, .. } => {
                        lifecycle.on_resize(width, height);
                    }
                    WindowEvent::FocusChanged(focused) => {
                        lifecycle.on_focus_changed(focused);
                    }
                    WindowEvent::CloseRequested => {
                        close_requested = true;
                    }
                }
            }
            if close_requested {
                break;
            }
            if !sent_init {
                let requested = handles.bootstrap_requested.lock().is_ok_and(|g| *g);
                if requested || started.elapsed() >= fallback {
                    push_init(requested);
                    sent_init = true;
                }
            }
            if let Err(err) = window.flush() {
                eprintln!("[window] {err}");
                disconnected = true;
                break;
            }
            let Some(read_guard) = window.prepare_read() else {
                continue;
            };
            let timeout_ms = next_poll_timeout_ms(started, deadline, fallback, sent_init);
            wl_ready.store(false, Ordering::Release);
            linker::shims::poll_thread_looper(timeout_ms);
            if wl_ready.load(Ordering::Acquire) {
                if let Err(err) = WaylandWindow::read_events(read_guard) {
                    eprintln!("[window] {err}");
                    disconnected = true;
                    break;
                }
            } else {
                drop(read_guard);
            }
        }

        drop(wl_fd_guard);
        lifecycle.shutdown(debug);

        if !close_requested
            && !disconnected
            && let Some(secs) = run_secs
        {
            anyhow::ensure!(sent_init, "InitParams were not sent within {secs}s");
        }
        if debug {
            let swaps = linker::shims::egl_swap_count();
            println!("[boot] 9/9 windowed run complete (eglSwapBuffers={swaps})");
        }
    } else {
        let secs = run_secs.unwrap_or(DEFAULT_HEADLESS_RUN_SECS);
        let dl = deadline.expect("headless run always has deadline");
        while Instant::now() < dl {
            if !sent_init {
                let requested = handles.bootstrap_requested.lock().is_ok_and(|g| *g);
                if requested || started.elapsed() >= fallback {
                    push_init(requested);
                    sent_init = true;
                }
            }
            let remaining_ms = dl
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(50) as i32;
            linker::shims::poll_thread_looper(remaining_ms.max(1));
        }

        lifecycle.shutdown(debug);
        anyhow::ensure!(sent_init, "InitParams were not sent within {secs}s");

        if debug {
            let swaps = linker::shims::egl_swap_count();
            println!("[boot] 9/9 headless run window complete ({secs}s, eglSwapBuffers={swaps})");
        }
    }

    Ok(())
}

fn next_poll_timeout_ms(
    started: Instant,
    deadline: Option<Instant>,
    fallback: Duration,
    sent_init: bool,
) -> i32 {
    let now = Instant::now();
    let mut cap = Duration::from_millis(50);
    if !sent_init {
        let fallback_left = fallback.saturating_sub(started.elapsed());
        cap = cap.min(fallback_left);
    }
    if let Some(dl) = deadline {
        cap = cap.min(dl.saturating_duration_since(now));
    }
    (cap.as_millis().min(50) as i32).max(1)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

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

    #[test]
    fn game_activity_lifecycle_orders_events_dedups_focus_and_shuts_down_idempotently() {
        static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

        fn record(ev: impl Into<String>) {
            EVENTS.lock().unwrap().push(ev.into());
        }

        unsafe extern "C" fn on_start(_: *mut JNIEnv, _: jobject, h: jlong) {
            record(format!("start:{h}"));
        }
        unsafe extern "C" fn on_resume(_: *mut JNIEnv, _: jobject, h: jlong) {
            record(format!("resume:{h}"));
        }
        unsafe extern "C" fn on_focus(_: *mut JNIEnv, _: jobject, h: jlong, f: jboolean) {
            record(format!("focus:{h}:{f}"));
        }
        unsafe extern "C" fn on_surf_created(_: *mut JNIEnv, _: jobject, h: jlong, _: jobject) {
            record(format!("surf_created:{h}"));
        }
        unsafe extern "C" fn on_surf_changed(
            _: *mut JNIEnv,
            _: jobject,
            h: jlong,
            _: jobject,
            fmt: jint,
            w: jint,
            height: jint,
        ) {
            record(format!("surf_changed:{h}:{fmt}:{w}x{height}"));
        }
        unsafe extern "C" fn on_cfg_changed(_: *mut JNIEnv, _: jobject, h: jlong, _: jobject) {
            record(format!("cfg_changed:{h}"));
        }
        unsafe extern "C" fn on_surf_destroyed(_: *mut JNIEnv, _: jobject, h: jlong, _: jobject) {
            record(format!("surf_destroyed:{h}"));
        }
        unsafe extern "C" fn on_pause(_: *mut JNIEnv, _: jobject, h: jlong) {
            record(format!("pause:{h}"));
        }
        unsafe extern "C" fn on_stop(_: *mut JNIEnv, _: jobject, h: jlong) {
            record(format!("stop:{h}"));
        }
        unsafe extern "C" fn on_terminate(_: *mut JNIEnv, _: jobject, h: jlong) {
            record(format!("terminate:{h}"));
        }

        EVENTS.lock().unwrap().clear();

        let fns = GameActivityFns {
            on_start: Some(on_start),
            on_resume: Some(on_resume),
            on_window_focus_changed: Some(on_focus),
            on_surface_created: Some(on_surf_created),
            on_surface_changed: Some(on_surf_changed),
            on_configuration_changed: Some(ConfigurationChangedFn::WithConfig(on_cfg_changed)),
            on_surface_destroyed: Some(SurfaceDestroyedFn::WithSurface(on_surf_destroyed)),
            on_pause: Some(on_pause),
            on_stop: Some(on_stop),
            terminate: Some(on_terminate),
        };

        {
            let mut lc = GameActivityLifecycle::new(
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                7,
                fns,
            );
            lc.start_and_present(1280, 720, false);
            lc.on_focus_changed(true);
            lc.on_resize(1920, 1080);
            lc.on_focus_changed(false);
            lc.on_focus_changed(false);
            lc.on_focus_changed(true);
            lc.shutdown(false);
            lc.shutdown(false);
            lc.on_resize(800, 600);
            lc.on_focus_changed(false);
        }

        let got = EVENTS.lock().unwrap().clone();
        assert_eq!(
            got,
            vec![
                "start:7",
                "resume:7",
                "focus:7:true",
                "surf_created:7",
                "surf_changed:7:1:1280x720",
                "cfg_changed:7",
                "surf_changed:7:1:1920x1080",
                "focus:7:false",
                "focus:7:true",
                "focus:7:false",
                "surf_destroyed:7",
                "pause:7",
                "stop:7",
                "terminate:7",
            ]
        );
    }

    #[test]
    fn game_activity_lifecycle_drop_runs_shutdown_with_handle_only_callbacks() {
        static DROP_EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

        fn record(ev: impl Into<String>) {
            DROP_EVENTS.lock().unwrap().push(ev.into());
        }

        unsafe extern "C" fn on_cfg(_: *mut JNIEnv, _: jobject, h: jlong) {
            record(format!("cfg:{h}"));
        }
        unsafe extern "C" fn on_surf_destroyed(_: *mut JNIEnv, _: jobject, h: jlong) {
            record(format!("surf_destroyed:{h}"));
        }
        unsafe extern "C" fn on_pause(_: *mut JNIEnv, _: jobject, h: jlong) {
            record(format!("pause:{h}"));
        }
        unsafe extern "C" fn on_stop(_: *mut JNIEnv, _: jobject, h: jlong) {
            record(format!("stop:{h}"));
        }
        unsafe extern "C" fn on_terminate(_: *mut JNIEnv, _: jobject, h: jlong) {
            record(format!("terminate:{h}"));
        }

        DROP_EVENTS.lock().unwrap().clear();

        let fns = GameActivityFns {
            on_configuration_changed: Some(ConfigurationChangedFn::HandleOnly(on_cfg)),
            on_surface_destroyed: Some(SurfaceDestroyedFn::HandleOnly(on_surf_destroyed)),
            on_pause: Some(on_pause),
            on_stop: Some(on_stop),
            terminate: Some(on_terminate),
            ..GameActivityFns::default()
        };

        {
            let mut lc = GameActivityLifecycle::new(
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                9,
                fns,
            );
            lc.start_and_present(640, 480, false);
            lc.on_resize(800, 600);
        }

        assert_eq!(
            *DROP_EVENTS.lock().unwrap(),
            vec![
                "cfg:9",
                "surf_destroyed:9",
                "pause:9",
                "stop:9",
                "terminate:9"
            ]
        );
    }
}
