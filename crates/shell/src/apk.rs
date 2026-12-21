use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub(crate) const ROBLOX_PKG: &str = "com.roblox.client";
const ROBLOX_BASE: &str = "com.roblox.client.apk";

pub(crate) fn resolve_apks(
    arg: Option<&PathBuf>,
    config_dir: &Path,
    abi: &str,
) -> Result<Vec<PathBuf>> {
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

#[cfg(feature = "miko")]
fn create_stage_dir(parent: &Path) -> Result<PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

    for _ in 0..64 {
        let seq = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{ROBLOX_PKG}.stage.{}.{seq}", std::process::id()));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("failed to create staging dir {}", candidate.display())
                });
            }
        }
    }
    anyhow::bail!("failed to allocate staging dir in {}", parent.display());
}

#[cfg(feature = "miko")]
fn stage_and_replace_apks(
    config_dir: &Path,
    pkg_dir: &Path,
    abi: &str,
    download: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let stage_root = create_stage_dir(config_dir)?;
    let res = (|| -> Result<()> {
        download(&stage_root)?;
        let stage_pkg = stage_root.join(ROBLOX_PKG);
        let staged = find_apks(&stage_pkg);
        anyhow::ensure!(
            staged
                .iter()
                .any(|p| runtime::apk_has_library(p, abi, "libroblox.so")),
            "downloaded APKs do not contain lib/{abi}/libroblox.so"
        );

        let backup = stage_root.join("backup");
        let had_existing = pkg_dir.exists();
        if had_existing {
            fs::rename(pkg_dir, &backup).with_context(|| {
                format!("failed to back up cached APKs at {}", pkg_dir.display())
            })?;
        }
        if let Err(err) = fs::rename(&stage_pkg, pkg_dir) {
            if had_existing {
                let _ = fs::rename(&backup, pkg_dir);
            }
            return Err(err).with_context(|| {
                format!("failed to install staged APKs into {}", pkg_dir.display())
            });
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&stage_root);
    res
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
        println!("downloading APK from google play (profile `{profile}` for `{abi}`)");
        let props_file = config_dir.join("device.properties");
        let props_text = fs::read_to_string(&props_file).ok();
        let (section, arch_override) = if props_text
            .as_deref()
            .is_some_and(|t| t.lines().any(|l| l.trim() == "[px_9a]"))
        {
            let arch = match abi {
                "x86_64" => Some(runtime::miko::Arch::X86_64),
                "arm64-v8a" => Some(runtime::miko::Arch::Arm64V8a),
                _ => None,
            };
            (Some("px_9a"), arch)
        } else if props_text
            .as_deref()
            .is_some_and(|t| t.lines().any(|l| l.trim() == format!("[{profile}]")))
        {
            (Some(profile), None)
        } else {
            (None, None)
        };
        let source = match section {
            Some(sec) => runtime::miko::DeviceSource::File {
                path: &props_file,
                section: sec,
                arch: arch_override,
            },
            None => runtime::miko::DeviceSource::Builtin(profile),
        };
        stage_and_replace_apks(config_dir, &pkg_dir, abi, |stage_root| {
            runtime::download_apk(ROBLOX_PKG, source, stage_root)
                .map(|_| ())
                .map_err(anyhow::Error::from)
        })?;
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

pub(crate) fn extract_libs(apks: &[PathBuf], lib_dir: &Path, abi: &str) -> Result<Vec<PathBuf>> {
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

pub(crate) fn extract_assets(apks: &[PathBuf], assets_dir: &Path) -> Result<()> {
    let mut count = 0;
    for apk in apks {
        let files = runtime::extract_assets_dir(apk, assets_dir)
            .with_context(|| format!("failed to extract assets from {}", apk.display()))?;
        count += files.len();
    }
    println!("extracted {count} asset files to {}", assets_dir.display());
    Ok(())
}

#[cfg(all(test, feature = "miko"))]
mod tests {
    use super::*;

    fn write_fake_apk(path: &Path, entry_name: &str) {
        use std::io::Write;

        let name = entry_name.as_bytes();
        let mut buf = Vec::new();

        // local file header
        buf.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&[0u8; 20]);
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(name);
        let cd_offset = buf.len() as u32;
        // central directory header (46 bytes before filename)
        buf.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&[0u8; 20]);
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&[0u8; 16]);
        buf.extend_from_slice(name);
        let cd_size = (buf.len() as u32) - cd_offset;
        // end of central directory
        buf.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        buf.extend_from_slice(&[0u8; 4]);
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&cd_size.to_le_bytes());
        buf.extend_from_slice(&cd_offset.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());

        let mut f = fs::File::create(path).unwrap();
        f.write_all(&buf).unwrap();
    }

    #[test]
    fn stage_and_replace_preserves_cache_on_failure_and_swaps_on_success() {
        let base = std::env::temp_dir().join(format!("cork_apk_stage_test_{}", std::process::id()));
        let pkg_dir = base.join(ROBLOX_PKG);
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&pkg_dir).unwrap();
        let existing = pkg_dir.join("old.apk");
        write_fake_apk(&existing, "lib/arm64-v8a/libroblox.so");

        // download failure preserves existing apks
        let err =
            stage_and_replace_apks(&base, &pkg_dir, "x86_64", |_| anyhow::bail!("network down"));
        assert!(err.is_err());
        assert!(existing.is_file());

        // wrong abi download preserves existing apks
        let err = stage_and_replace_apks(&base, &pkg_dir, "x86_64", |stage| {
            let dir = stage.join(ROBLOX_PKG);
            fs::create_dir_all(&dir)?;
            write_fake_apk(&dir.join("wrong.apk"), "lib/arm64-v8a/libroblox.so");
            Ok(())
        });
        assert!(err.is_err());
        assert!(existing.is_file());

        // valid replacement replaces cache cleanly
        stage_and_replace_apks(&base, &pkg_dir, "x86_64", |stage| {
            let dir = stage.join(ROBLOX_PKG);
            fs::create_dir_all(&dir)?;
            write_fake_apk(&dir.join("good.apk"), "lib/x86_64/libroblox.so");
            Ok(())
        })
        .unwrap();
        assert!(!existing.exists());
        assert!(pkg_dir.join("good.apk").is_file());

        let _ = fs::remove_dir_all(&base);
    }
}
