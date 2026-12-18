mod apk;

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use jni::roblox::RobloxConfig;
use jni::{DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH, WindowMetrics};
use linker::window::WaylandWindow;
use shell::{boot, cli};

const APP_ID: &str = "owo.cork.shell";

fn default_abi() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64-v8a"
    } else if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        "arm64-v8a"
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("[error] {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode> {
    let matches = cli::build_cli().get_matches();

    if let Some(("info", _)) = matches.subcommand() {
        println!("version: {}", shell::VERSION);
        println!("aID: {APP_ID}");
        println!("default ABI: {}", default_abi());
        return Ok(ExitCode::SUCCESS);
    }

    let debug = matches.get_flag("debug");
    let headless = matches.get_flag("headless");
    let abi = matches
        .get_one::<String>("abi")
        .map_or_else(|| default_abi().to_string(), Clone::clone);
    let dump_jni = matches.get_one::<PathBuf>("dump-jni").map(PathBuf::as_path);
    let run_secs = matches.get_one::<u64>("run-secs").copied();

    let config_path = match matches.get_one::<PathBuf>("data-dir") {
        Some(dir) => {
            fs::create_dir_all(dir)
                .with_context(|| format!("failed to create data dir {}", dir.display()))?;
            dir.clone()
        }
        None => runtime::initialize_config_dir().context("failed to initialize config dir")?,
    };
    if debug {
        println!("[dbg] data dir: {}", config_path.display());
    }

    let apks = apk::resolve_apks(matches.get_one::<PathBuf>("apk"), &config_path, &abi)?;

    let lib_dir = config_path.join("lib").join(&abi);
    let assets_dir = config_path.join("assets");
    let files_dir = config_path.join("files");
    let cache_dir = config_path.join("cache");
    let external_dir = config_path.join("external");
    for dir in [&lib_dir, &assets_dir, &files_dir, &cache_dir, &external_dir] {
        fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
    }

    let extracted_libs = apk::extract_libs(&apks, &lib_dir, &abi)?;
    apk::extract_assets(&apks, &assets_dir)?;

    let loader = linker::AndroidLoader::new()
        .map_err(|err| anyhow::anyhow!("failed to initialize melon/usagi loader: {err}"))?;
    loader.set_headless_surface(headless);

    let shims_dir =
        runtime::setup_system_shims(&config_path).unwrap_or_else(|_| config_path.join("shims"));
    let search_path = format!("{}:{}", shims_dir.display(), lib_dir.display());
    let dir_unresolved = loader
        .set_search_path(Path::new(&search_path))
        .map_err(|err| anyhow::anyhow!("{err}"))?;

    if debug {
        println!(
            "[dbg] usagi VM initialized (JavaVM: {:p}, JNIEnv: {:p})",
            loader.vm().java_vm().unwrap_or(std::ptr::null_mut()),
            loader.vm().jni_env().unwrap_or(std::ptr::null_mut()),
        );
        println!("[dbg] melon search path: {search_path}");
        if !dir_unresolved.is_empty() {
            println!(
                "[dbg] unresolved symbols across dir ({}): {:?}",
                dir_unresolved.len(),
                dir_unresolved
            );
        }
    }

    if let Some(roblox_so) = extracted_libs
        .iter()
        .find(|p| p.file_name() == Some(OsStr::new("libroblox.so")))
    {
        let (mut wl_window, metrics) = if headless {
            let metrics = Arc::new(WindowMetrics::headless_default());
            loader.register_headless_window(Arc::clone(&metrics));
            (None, metrics)
        } else {
            let mut window =
                WaylandWindow::open(DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT, "cork")
                    .map_err(|err| anyhow::anyhow!("{err}"))?;
            window.activate();
            let metrics = window.metrics();
            (Some(window), metrics)
        };

        let roblox_cfg = RobloxConfig {
            files_dir,
            cache_dir,
            external_dir,
            assets_dir,
            base_url: "https://www.roblox.com/".to_string(),
            roblox_version: "2.749.1427".to_string(),
            package_name: apk::ROBLOX_PKG.to_string(),
            abi: abi.clone(),
            metrics,
        };
        boot::boot_roblox(
            &loader,
            roblox_so,
            &roblox_cfg,
            wl_window.as_mut(),
            run_secs,
            dump_jni,
            debug,
        )?;
        drop(wl_window);
    } else {
        anyhow::bail!(
            "libroblox.so not found in extracted ABI `{abi}` libraries ({})",
            lib_dir.display()
        );
    }

    let _ = std::io::Write::flush(&mut std::io::stdout());
    let _ = std::io::Write::flush(&mut std::io::stderr());
    Ok(ExitCode::SUCCESS)
}
