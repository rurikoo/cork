#![allow(unsafe_code)]

mod event_loop;
mod input;
mod input_state;
#[cfg(test)]
mod input_tests;
mod keymap;
mod lifecycle;
mod signal;
mod startup;
#[cfg(test)]
mod tests;
mod textbox;

use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use jni::roblox::{RobloxConfig, RobloxHandles, setup_roblox_jni};
use jni_sys::{JNIEnv, jclass, jobject};
use linker::AndroidLoader;
use linker::window::WaylandWindow;

const DEFAULT_HEADLESS_RUN_SECS: u64 = 5;

/// boot roblox through `JNI_OnLoad` and run init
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

    if window.is_some()
        && let Some(offset) = linker::elf::find_textbox_hide_offset(roblox_so)
    {
        handles.textbox_hide_offset.store(offset, Ordering::Release);
        if debug {
            println!("[boot] detected RBX::TextBox native-overlay hide offset 0x{offset:x}");
        }
    }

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

    let settings = startup::init_engine_settings(&env, loader, lib_idx, cfg, handles, debug)?;
    let mut activity =
        startup::initialize_game_activity(&env, loader, lib_idx, cfg, handles, debug)?;

    let device_params = handles.device_params.as_object(&env)?;
    let init_params = handles.init_params.as_object(&env)?;

    let snap = cfg.metrics.snapshot();
    activity
        .lifecycle
        .start_and_present(snap.width, snap.height, debug);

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
            (settings.set_device_info)(
                raw_env,
                settings.settings_cls.as_raw(),
                device_params.as_raw(),
            );
            set_init_params(
                raw_env,
                settings.main_act_cls.as_raw(),
                init_params.as_raw(),
            );
        }
    };

    if let Some(window) = window {
        let mut input = input::InputBridge::resolve(&env, loader, lib_idx, debug);
        event_loop::run_windowed_loop(
            window,
            &mut activity.lifecycle,
            &mut input,
            handles,
            run_secs,
            debug,
            push_init,
        )
    } else {
        event_loop::run_headless_loop(&mut activity.lifecycle, handles, run_secs, debug, push_init)
    }
}
