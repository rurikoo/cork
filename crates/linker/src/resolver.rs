use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, c_void};
use std::fs;
use std::path::Path;
use std::sync::Mutex;

use melon::{Linker, VirtualLibrary};

use crate::elf;
use crate::shims::{self, SymTable};

/// symbols provided internally by melon's bionic 'libdl.so' virtual library
const BIONIC_LIBDL_SYMS: &[&str] = &[
    "dlopen",
    "dlsym",
    "dlclose",
    "dlerror",
    "dladdr",
    "dlvsym",
    "dl_iterate_phdr",
    "android_dlopen_ext",
];

pub struct SymbolResolver {
    h_libc: *mut c_void,
    h_libm: *mut c_void,
    h_libz: *mut c_void,
    h_libegl: *mut c_void,
    h_libgles: *mut c_void,

    vl_libc: VirtualLibrary,
    vl_libm: VirtualLibrary,
    vl_libz: VirtualLibrary,
    vl_libegl: VirtualLibrary,
    vl_libgles: VirtualLibrary,
    vl_libgles3: VirtualLibrary,
    _static_vlibs: Vec<VirtualLibrary>,

    resolved_symbols: Mutex<HashSet<String>>,
}

unsafe impl Send for SymbolResolver {}
unsafe impl Sync for SymbolResolver {}

impl SymbolResolver {
    pub fn new(linker: Linker) -> Result<Self, melon::Error> {
        let mut resolved: HashSet<String> =
            BIONIC_LIBDL_SYMS.iter().map(|s| (*s).to_string()).collect();

        let h_libc = open_host_lib(&["libc.so.6", "libc.so"]);
        let h_libm = open_host_lib(&["libm.so.6", "libm.so"]);
        let h_libz = open_host_lib(&["libz.so.1", "libz.so"]);
        let h_libegl = open_host_lib(&["libEGL.so.1", "libEGL.so"]);
        let h_libgles = open_host_lib(&["libGLESv2.so.2", "libGLESv2.so", "libGLESv3.so"]);

        let record = |set: &mut HashSet<String>, syms: &SymTable| {
            set.extend(syms.iter().map(|(name, _)| (*name).to_string()));
        };

        let libc_shims = shims::libc_shims();
        record(&mut resolved, &libc_shims);
        let vl_libc = unsafe { linker.load_virtual_library("libc.so", libc_shims)? };

        let egl_shims = unsafe { shims::egl_shims(h_libegl) };
        record(&mut resolved, &egl_shims);
        let vl_libegl = unsafe { linker.load_virtual_library("libEGL.so", egl_shims)? };

        let vl_libm = unsafe { linker.load_virtual_library::<&str>("libm.so", [])? };
        let vl_libz = unsafe { linker.load_virtual_library::<&str>("libz.so", [])? };
        let vl_libgles = unsafe { linker.load_virtual_library::<&str>("libGLESv2.so", [])? };
        let vl_libgles3 = unsafe { linker.load_virtual_library::<&str>("libGLESv3.so", [])? };

        let mut static_vlibs = Vec::new();
        for (soname, table) in shims::static_libraries() {
            record(&mut resolved, &table);
            static_vlibs.push(unsafe { linker.load_virtual_library(soname, table)? });
        }

        Ok(Self {
            h_libc,
            h_libm,
            h_libz,
            h_libegl,
            h_libgles,
            vl_libc,
            vl_libm,
            vl_libz,
            vl_libegl,
            vl_libgles,
            vl_libgles3,
            _static_vlibs: static_vlibs,
            resolved_symbols: Mutex::new(resolved),
        })
    }

    /// resolve undefined ELF symbols against host shared libraries and populate virtual libs;
    /// returns any symbols that remained unresolved
    pub fn resolve_symbols(&self, symbols: &HashSet<String>) -> Result<Vec<String>, melon::Error> {
        let mut resolved = self.resolved_symbols.lock().unwrap();
        let (mut new_libc, mut new_libm, mut new_libz, mut new_libegl, mut new_libgles) = (
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
        );
        let mut newly_resolved = Vec::new();
        let mut unresolved = Vec::new();

        for sym in symbols {
            // keep weak section bounds unresolved (0) when empty
            if resolved.contains(sym) || sym.starts_with("__start_") || sym.starts_with("__stop_") {
                continue;
            }
            let Ok(c_sym) = CString::new(sym.as_str()) else {
                continue;
            };

            if sym.starts_with("gl")
                && let Some(s) = dlsym_from(self.h_libgles, &c_sym)
            {
                new_libgles.insert(sym.clone(), s);
            } else if sym.starts_with("egl")
                && let Some(s) = dlsym_from(self.h_libegl, &c_sym)
            {
                new_libegl.insert(sym.clone(), s);
            } else if is_zlib_sym(sym)
                && let Some(s) = dlsym_from(self.h_libz, &c_sym)
            {
                new_libz.insert(sym.clone(), s);
            } else if let Some(s) = dlsym_from(self.h_libm, &c_sym) {
                new_libm.insert(sym.clone(), s);
                new_libc.insert(sym.clone(), s);
            } else if let Some(s) =
                dlsym_from(self.h_libc, &c_sym).or_else(|| dlsym_default(&c_sym))
            {
                new_libc.insert(sym.clone(), s);
            } else {
                unresolved.push(sym.clone());
                continue;
            }
            newly_resolved.push(sym.clone());
        }

        if !new_libgles.is_empty() {
            unsafe {
                self.vl_libgles3
                    .relocate(new_libgles.iter().map(|(k, &v)| (k.as_str(), v)))?;
            }
        }
        for (vl, map) in [
            (&self.vl_libc, new_libc),
            (&self.vl_libm, new_libm),
            (&self.vl_libz, new_libz),
            (&self.vl_libegl, new_libegl),
            (&self.vl_libgles, new_libgles),
        ] {
            if !map.is_empty() {
                unsafe { vl.relocate(map)? };
            }
        }
        resolved.extend(newly_resolved);

        unresolved.sort();
        Ok(unresolved)
    }

    pub fn scan_and_resolve_file(&self, path: &Path) -> Result<Vec<String>, melon::Error> {
        let und_syms = elf::get_undefined_symbols(path);
        if und_syms.is_empty() {
            Ok(Vec::new())
        } else {
            self.resolve_symbols(&und_syms)
        }
    }

    pub fn scan_and_resolve_dir(&self, dir: &Path) -> Result<Vec<String>, melon::Error> {
        let Ok(entries) = fs::read_dir(dir) else {
            return Ok(Vec::new());
        };

        let mut all_und = HashSet::new();
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().is_some_and(|ext| ext == "so") {
                all_und.extend(elf::get_undefined_symbols(&p));
            }
        }

        if all_und.is_empty() {
            Ok(Vec::new())
        } else {
            self.resolve_symbols(&all_und)
        }
    }
}

fn dlsym_from(handle: *mut c_void, sym: &CStr) -> Option<*mut c_void> {
    if handle.is_null() {
        return None;
    }
    let ptr = unsafe { libc::dlsym(handle, sym.as_ptr()) };
    (!ptr.is_null()).then_some(ptr)
}

fn dlsym_default(sym: &CStr) -> Option<*mut c_void> {
    // RTLD_DEFAULT is null on glibc, so bypass the handle null check
    let ptr = unsafe { libc::dlsym(libc::RTLD_DEFAULT, sym.as_ptr()) };
    (!ptr.is_null()).then_some(ptr)
}

fn is_zlib_sym(sym: &str) -> bool {
    sym.starts_with("inflate")
        || sym.starts_with("deflate")
        || sym.starts_with("crc32")
        || sym.starts_with("adler32")
        || sym.starts_with("zlib")
        || sym.starts_with("gz")
        || matches!(
            sym,
            "compress" | "compress2" | "compressBound" | "uncompress" | "zError"
        )
}

fn open_host_lib(candidates: &[&str]) -> *mut c_void {
    for name in candidates {
        if let Ok(c_str) = CString::new(*name) {
            let handle =
                unsafe { libc::dlopen(c_str.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
            if !handle.is_null() {
                return handle;
            }
        }
    }
    std::ptr::null_mut()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dlsym_default_resolves_when_null_handle_does_not() {
        assert!(dlsym_from(std::ptr::null_mut(), c"malloc").is_none());
        assert!(dlsym_default(c"malloc").is_some());
    }

    #[test]
    fn resolver_registers_libglesv3_and_relocates_ok() {
        let linker = Linker::init();
        let resolver = SymbolResolver::new(linker).expect("SymbolResolver init");
        assert!(
            unsafe { linker.open(Path::new("libGLESv3.so"), melon::OpenFlags::NOLOAD) }.is_ok()
        );
        let syms = HashSet::from([
            "malloc".to_string(),
            "definitely_missing_cork_sym".to_string(),
        ]);
        let unresolved = resolver.resolve_symbols(&syms).expect("resolve_symbols");
        assert_eq!(unresolved, vec!["definitely_missing_cork_sym".to_string()]);
    }
}
