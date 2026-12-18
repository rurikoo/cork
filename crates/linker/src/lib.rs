#![allow(unsafe_code)]

pub mod elf;
pub mod resolver;
pub mod shims;
pub mod window;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex};

use jni::{JniVm, WindowMetrics};
use melon::{Library, Linker, OpenFlags};
use resolver::SymbolResolver;

pub use melon;

pub struct AndroidLoader {
    vm: JniVm,
    linker: Linker,
    resolver: SymbolResolver,
    loaded: Mutex<Vec<Library>>,
}

impl AndroidLoader {
    /// initialize a new loader backed by 'melon' and 'usagi'
    pub fn new() -> Result<Self, String> {
        let vm = JniVm::new().map_err(|e| format!("usagi VM init failed: {e}"))?;
        let linker = Linker::init();
        let resolver = SymbolResolver::new(linker)
            .map_err(|e| format!("melon virtual library setup failed: {e}"))?;
        Ok(Self {
            vm,
            linker,
            resolver,
            loaded: Mutex::new(Vec::new()),
        })
    }

    /// configure the extracted APK 'assets/' directory
    pub fn set_assets_dir(&self, dir: PathBuf) {
        shims::set_assets_dir(dir);
    }

    /// configure the active Android ABI reported via system properties
    pub fn set_abi(&self, abi: String) {
        shims::set_abi(abi);
    }

    /// switch between headless pbuffer and wayland window surfaces
    pub fn set_headless_surface(&self, headless: bool) {
        shims::set_headless_surface(headless);
    }

    /// register a headless native window using shared metrics
    pub fn register_headless_window(&self, metrics: Arc<WindowMetrics>) {
        window::register_headless_window(metrics);
    }

    /// set search directories for android bionic library resolution
    pub fn set_search_path(&self, path: &Path) -> Result<Vec<String>, String> {
        self.linker
            .update_ld_library_path(path.as_os_str())
            .map_err(|e| format!("melon update_ld_library_path failed: {e}"))?;

        let mut unresolved = Vec::new();
        for dir in std::env::split_paths(path.as_os_str()) {
            if !dir.as_os_str().is_empty() {
                unresolved.extend(
                    self.resolver
                        .scan_and_resolve_dir(&dir)
                        .map_err(|e| format!("melon symbol relocation failed: {e}"))?,
                );
            }
        }
        unresolved.sort();
        unresolved.dedup();
        Ok(unresolved)
    }

    /// open an android native library (.so) with melon and keep it loaded
    /// returns the index of the loaded library and any symbols unresolved before `dlopen`
    pub fn open_library(&self, path: &Path) -> Result<(usize, Vec<String>), String> {
        let unresolved = self
            .resolver
            .scan_and_resolve_file(path)
            .map_err(|e| format!("melon symbol relocation failed: {e}"))?;
        let lib = unsafe { self.linker.open(path, OpenFlags::NOW | OpenFlags::GLOBAL) }
            .map_err(|e| format!("melon failed to load {}: {e}", path.display()))?;

        let mut loaded = self.loaded.lock().unwrap();
        let idx = loaded.len();
        loaded.push(lib);
        Ok((idx, unresolved))
    }

    fn invoke_jni_onload(
        &self,
        onload: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32>,
    ) -> Result<i32, String> {
        let Some(func) = onload else {
            return Ok(0);
        };
        let java_vm = self
            .vm
            .java_vm()
            .map_err(|e| format!("JavaVM unavailable: {e}"))?;
        let ver = unsafe { func(java_vm, ptr::null_mut()) };
        if !matches!(
            ver,
            jni_sys::JNI_VERSION_1_1
                | jni_sys::JNI_VERSION_1_2
                | jni_sys::JNI_VERSION_1_4
                | jni_sys::JNI_VERSION_1_6
                | jni_sys::JNI_VERSION_1_8
        ) {
            return Err(format!("JNI_OnLoad returned unsupported version 0x{ver:x}"));
        }
        Ok(ver)
    }

    /// invoke `JNI_OnLoad` on a loaded library by index, returning the JNI version (or 0 if absent)
    pub fn call_jni_onload(&self, idx: usize) -> Result<i32, String> {
        let onload = {
            let loaded = self.loaded.lock().unwrap();
            let lib = loaded
                .get(idx)
                .ok_or_else(|| format!("invalid library handle index {idx}"))?;
            unsafe { lib.symbol("JNI_OnLoad").ok() }
        };
        self.invoke_jni_onload(onload)
    }

    /// load an android native library (.so) and invoke its `JNI_OnLoad`
    pub fn load_library(&self, path: &Path) -> Result<i32, String> {
        let _ = self
            .resolver
            .scan_and_resolve_file(path)
            .map_err(|e| format!("melon symbol relocation failed: {e}"))?;
        let lib = unsafe { self.linker.open(path, OpenFlags::NOW | OpenFlags::GLOBAL) }
            .map_err(|e| format!("melon failed to load {}: {e}", path.display()))?;
        let onload = unsafe { lib.symbol("JNI_OnLoad").ok() };
        let ver = self.invoke_jni_onload(onload)?;
        self.loaded.lock().unwrap().push(lib);
        Ok(ver)
    }

    /// look up a raw symbol address in a loaded library by index
    pub fn get_symbol(&self, idx: usize, name: &str) -> Result<*mut c_void, String> {
        let loaded = self.loaded.lock().unwrap();
        let lib = loaded
            .get(idx)
            .ok_or_else(|| format!("invalid library handle index {idx}"))?;
        lib.symbol_raw(name)
            .map_err(|e| format!("symbol `{name}` lookup failed: {e}"))
    }

    /// direct access to the underlying `JniVm`
    #[must_use]
    pub fn vm(&self) -> &JniVm {
        &self.vm
    }

    /// direct access to the underlying `melon::Linker`.
    #[must_use]
    pub fn linker(&self) -> Linker {
        self.linker
    }
}
