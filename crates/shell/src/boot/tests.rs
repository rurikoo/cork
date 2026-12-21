use std::ptr;
use std::sync::Mutex;

use jni_sys::{JNIEnv, jboolean, jint, jlong, jobject};

use super::lifecycle::{
    ConfigurationChangedFn, GameActivityFns, GameActivityLifecycle, SurfaceDestroyedFn,
};
use super::sync_cacert;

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

#[test]
fn headless_loop_runs_lifecycle_shutdown_on_sigterm() {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use jni::roblox::{RobloxConfig, setup_roblox_jni};
    use jni::{JniVm, WindowMetrics};

    static SIG_EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    unsafe extern "C" fn on_focus(_: *mut JNIEnv, _: jobject, _: jlong, focused: jboolean) {
        SIG_EVENTS
            .lock()
            .unwrap()
            .push(if focused { "focus:1" } else { "focus:0" });
    }
    unsafe extern "C" fn on_surf_destroyed(_: *mut JNIEnv, _: jobject, _: jlong) {
        SIG_EVENTS.lock().unwrap().push("surf_destroyed");
    }
    unsafe extern "C" fn on_pause(_: *mut JNIEnv, _: jobject, _: jlong) {
        SIG_EVENTS.lock().unwrap().push("pause");
    }
    unsafe extern "C" fn on_stop(_: *mut JNIEnv, _: jobject, _: jlong) {
        SIG_EVENTS.lock().unwrap().push("stop");
    }
    unsafe extern "C" fn on_terminate(_: *mut JNIEnv, _: jobject, _: jlong) {
        SIG_EVENTS.lock().unwrap().push("terminate");
    }

    let _sig_lock = super::signal::SIGNAL_TEST_LOCK.lock().unwrap();
    SIG_EVENTS.lock().unwrap().clear();

    let vm = JniVm::new().unwrap();
    let cfg = RobloxConfig {
        files_dir: PathBuf::from("/tmp"),
        cache_dir: PathBuf::from("/tmp"),
        external_dir: PathBuf::from("/tmp"),
        assets_dir: PathBuf::from("/tmp"),
        base_url: "https://www.roblox.com/".to_string(),
        roblox_version: "0.0.0".to_string(),
        package_name: "com.roblox.client".to_string(),
        abi: "x86_64".to_string(),
        metrics: Arc::new(WindowMetrics::headless_default()),
    };
    let handles = setup_roblox_jni(vm.vm(), &cfg).unwrap();

    let fns = GameActivityFns {
        on_window_focus_changed: Some(on_focus),
        on_surface_destroyed: Some(SurfaceDestroyedFn::HandleOnly(on_surf_destroyed)),
        on_pause: Some(on_pause),
        on_stop: Some(on_stop),
        terminate: Some(on_terminate),
        ..GameActivityFns::default()
    };

    std::thread::spawn(move || {
        linker::shims::prepare_thread_looper().unwrap();
        let mut lc = GameActivityLifecycle::new(
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            11,
            fns,
        );
        lc.start_and_present(640, 480, false);

        let target = unsafe { libc::pthread_self() };
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            unsafe { libc::pthread_kill(target, libc::SIGTERM) };
        });

        let start = Instant::now();
        let res = super::event_loop::run_headless_loop(&mut lc, &handles, Some(10), false, |_| {});
        let elapsed = start.elapsed();
        sender.join().unwrap();

        assert!(res.is_ok(), "unexpected error on SIGTERM: {res:?}");
        assert!(
            elapsed < Duration::from_secs(2),
            "expected prompt SIGTERM exit, took {elapsed:?}"
        );
    })
    .join()
    .unwrap();

    assert_eq!(
        *SIG_EVENTS.lock().unwrap(),
        vec![
            "focus:1",
            "focus:0",
            "surf_destroyed",
            "pause",
            "stop",
            "terminate"
        ]
    );
}
