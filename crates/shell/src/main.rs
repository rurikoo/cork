use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use jni::roblox::RobloxConfig;
use shell::{boot, cli};

const APP_ID: &str = "owo.cork.shell";
const ROBLOX_PKG: &str = "com.roblox.client";
const ROBLOX_BASE: &str = "com.roblox.client.apk";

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
    #[cfg(not(feature = "gui"))]
    anyhow::ensure!(
        !matches.get_flag("gui"),
        "--gui requires building cork with the `gui` feature enabled"
    );
    let headless =
        matches.get_flag("headless") || !matches.get_flag("gui") || !cfg!(feature = "gui");
    let abi = matches
        .get_one::<String>("abi")
        .map_or_else(|| default_abi().to_string(), Clone::clone);
    let dump_jni = matches.get_one::<PathBuf>("dump-jni").map(PathBuf::as_path);
    let run_secs = matches.get_one::<u64>("run-secs").copied().unwrap_or(5);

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

    let apks = resolve_apks(matches.get_one::<PathBuf>("apk"), &config_path, &abi)?;

    let lib_dir = config_path.join("lib").join(&abi);
    let assets_dir = config_path.join("assets");
    let files_dir = config_path.join("files");
    let cache_dir = config_path.join("cache");
    let external_dir = config_path.join("external");
    for dir in [&lib_dir, &assets_dir, &files_dir, &cache_dir, &external_dir] {
        fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
    }

    let extracted_libs = extract_libs(&apks, &lib_dir, &abi)?;
    extract_assets(&apks, &assets_dir)?;

    let loader = linker::AndroidLoader::new()
        .map_err(|err| anyhow::anyhow!("failed to initialize melon/usagi loader: {err}"))?;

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
        let roblox_cfg = RobloxConfig {
            files_dir,
            cache_dir,
            external_dir,
            assets_dir,
            base_url: "https://www.roblox.com/".to_string(),
            roblox_version: "2.749.1427".to_string(),
            package_name: ROBLOX_PKG.to_string(),
            width: 1280,
            height: 720,
        };
        boot::boot_roblox(&loader, roblox_so, &roblox_cfg, run_secs, dump_jni, debug)?;
    } else {
        anyhow::bail!(
            "libroblox.so not found in extracted ABI `{abi}` libraries ({})",
            lib_dir.display()
        );
    }

    if headless {
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let _ = std::io::Write::flush(&mut std::io::stderr());
        std::process::exit(0);
    }

    #[cfg(feature = "gui")]
    {
        use gtk4::Application;
        use gtk4::prelude::*;

        if debug {
            println!("[dbg] launching gtk4 window...");
        }
        let app = Application::builder().application_id(APP_ID).build();
        app.connect_activate(shell::build_ui);
        gtk4::glib::timeout_add_local(std::time::Duration::from_millis(16), || {
            linker::shims::poll_thread_looper(0);
            gtk4::glib::ControlFlow::Continue
        });
        let status = app.run_with_args::<&str>(&[]);
        Ok(if status == gtk4::glib::ExitCode::SUCCESS {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }

    #[cfg(not(feature = "gui"))]
    Ok(ExitCode::SUCCESS)
}

fn resolve_apks(arg: Option<&PathBuf>, config_dir: &Path, abi: &str) -> Result<Vec<PathBuf>> {
    match arg {
        Some(path) => {
            anyhow::ensure!(path.exists(), "APK not found: {}", path.display());
            println!("using APK: {}", path.display());
            Ok(vec![path.clone()])
        }
        None => ensure_roblox_apks(config_dir, abi),
    }
}

#[cfg(feature = "miko")]
fn download_profile_for_abi(abi: &str) -> Result<&'static str> {
    match abi {
        "x86_64" => Ok("google_kiwi_x86_64"),
        "arm64-v8a" => Ok("px_9a"),
        _ => anyhow::bail!("no builtin Play download profile for ABI `{abi}` (pass --apk <PATH>)"),
    }
}

fn ensure_roblox_apks(config_dir: &Path, abi: &str) -> Result<Vec<PathBuf>> {
    let pkg_dir = config_dir.join(ROBLOX_PKG);
    let mut apks = find_apks(&pkg_dir);

    #[cfg(feature = "miko")]
    if apks.is_empty()
        || !apks
            .iter()
            .any(|p| runtime::apk_has_library(p, abi, "libroblox.so"))
    {
        let profile = download_profile_for_abi(abi)?;
        for stale in &apks {
            let _ = fs::remove_file(stale);
        }
        println!("downloading APK from google play (profile `{profile}` for `{abi}`)");
        runtime::miko::download_apk(
            ROBLOX_PKG,
            runtime::miko::DeviceSource::Builtin(profile),
            None,
            config_dir,
        )?;
        apks = find_apks(&pkg_dir);
    }

    anyhow::ensure!(
        !apks.is_empty(),
        "no .apk files found in {} (pass --apk <PATH>)",
        pkg_dir.display()
    );
    anyhow::ensure!(
        apks.iter()
            .any(|p| runtime::apk_has_library(p, abi, "libroblox.so")),
        "cached APKs in {} do not contain lib/{abi}/libroblox.so (pass --apk <PATH>)",
        pkg_dir.display()
    );

    apks.sort_by_key(|p| p.file_name() != Some(OsStr::new(ROBLOX_BASE)));
    Ok(apks)
}

fn find_apks(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("apk"))
        .collect()
}

fn extract_libs(apks: &[PathBuf], lib_dir: &Path, abi: &str) -> Result<Vec<PathBuf>> {
    let mut libs = Vec::new();
    for apk in apks {
        let files = runtime::extract_libraries(apk, lib_dir, Some(abi))
            .with_context(|| format!("failed to extract libraries from {}", apk.display()))?;
        libs.extend(files);
    }
    println!(
        "extracted {} libraries for `{abi}` to {}",
        libs.len(),
        lib_dir.display()
    );
    Ok(libs)
}

fn extract_assets(apks: &[PathBuf], assets_dir: &Path) -> Result<()> {
    let mut count = 0;
    for apk in apks {
        let files = runtime::extract_assets_dir(apk, assets_dir)
            .with_context(|| format!("failed to extract assets from {}", apk.display()))?;
        count += files.len();
    }
    println!("extracted {count} asset files to {}", assets_dir.display());
    Ok(())
}
