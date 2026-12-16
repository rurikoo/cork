use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::fd::{AsRawFd, OwnedFd};
use std::ptr;
use std::sync::OnceLock;

use wayland_client::protocol::wl_keyboard::KeymapFormat;

use super::KeyModifiers;
use super::xkb_fallback::{FallbackMods, fallback_translate, filter_control_chars};

const XKB_CONTEXT_NO_FLAGS: u32 = 0;
const XKB_KEYMAP_FORMAT_TEXT_V1: u32 = 1;
const XKB_KEYMAP_COMPILE_NO_FLAGS: u32 = 0;
const XKB_STATE_MODS_EFFECTIVE: u32 = 1 << 3;

#[repr(C)]
struct XkbContext {
    _opaque: [u8; 0],
}

#[repr(C)]
struct XkbKeymap {
    _opaque: [u8; 0],
}

#[repr(C)]
struct XkbStateRaw {
    _opaque: [u8; 0],
}

type ContextNewFn = unsafe extern "C" fn(u32) -> *mut XkbContext;
type ContextUnrefFn = unsafe extern "C" fn(*mut XkbContext);
type KeymapNewFromBufferFn =
    unsafe extern "C" fn(*mut XkbContext, *const c_char, usize, u32, u32) -> *mut XkbKeymap;
type KeymapUnrefFn = unsafe extern "C" fn(*mut XkbKeymap);
type StateNewFn = unsafe extern "C" fn(*mut XkbKeymap) -> *mut XkbStateRaw;
type StateUnrefFn = unsafe extern "C" fn(*mut XkbStateRaw);
type StateUpdateMaskFn =
    unsafe extern "C" fn(*mut XkbStateRaw, u32, u32, u32, u32, u32, u32) -> u32;
type StateModNameIsActiveFn = unsafe extern "C" fn(*mut XkbStateRaw, *const c_char, u32) -> c_int;
type StateKeyGetOneSymFn = unsafe extern "C" fn(*mut XkbStateRaw, u32) -> u32;
type StateKeyGetUtf8Fn = unsafe extern "C" fn(*mut XkbStateRaw, u32, *mut c_char, usize) -> c_int;

struct XkbFns {
    context_new: ContextNewFn,
    context_unref: ContextUnrefFn,
    keymap_new_from_buffer: KeymapNewFromBufferFn,
    keymap_unref: KeymapUnrefFn,
    state_new: StateNewFn,
    state_unref: StateUnrefFn,
    state_update_mask: StateUpdateMaskFn,
    state_mod_name_is_active: StateModNameIsActiveFn,
    state_key_get_one_sym: StateKeyGetOneSymFn,
    state_key_get_utf8: StateKeyGetUtf8Fn,
}

static XKB_FNS: OnceLock<Option<XkbFns>> = OnceLock::new();

fn load_sym<T>(handle: *mut c_void, name: &CStr) -> Option<T> {
    let ptr = unsafe { libc::dlsym(handle, name.as_ptr()) };
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
}

fn xkb_fns() -> Option<&'static XkbFns> {
    XKB_FNS
        .get_or_init(|| {
            let handle = unsafe {
                libc::dlopen(
                    c"libxkbcommon.so.0".as_ptr(),
                    libc::RTLD_LAZY | libc::RTLD_LOCAL,
                )
            };
            if handle.is_null() {
                return None;
            }
            let fns = (|| -> Option<XkbFns> {
                Some(XkbFns {
                    context_new: load_sym(handle, c"xkb_context_new")?,
                    context_unref: load_sym(handle, c"xkb_context_unref")?,
                    keymap_new_from_buffer: load_sym(handle, c"xkb_keymap_new_from_buffer")?,
                    keymap_unref: load_sym(handle, c"xkb_keymap_unref")?,
                    state_new: load_sym(handle, c"xkb_state_new")?,
                    state_unref: load_sym(handle, c"xkb_state_unref")?,
                    state_update_mask: load_sym(handle, c"xkb_state_update_mask")?,
                    state_mod_name_is_active: load_sym(handle, c"xkb_state_mod_name_is_active")?,
                    state_key_get_one_sym: load_sym(handle, c"xkb_state_key_get_one_sym")?,
                    state_key_get_utf8: load_sym(handle, c"xkb_state_key_get_utf8")?,
                })
            })();
            if fns.is_none() {
                unsafe { libc::dlclose(handle) };
            }
            fns
        })
        .as_ref()
}

#[cfg(test)]
pub(crate) fn is_libxkbcommon_loaded() -> bool {
    xkb_fns().is_some()
}

pub(crate) struct XkbState {
    ctx: *mut XkbContext,
    keymap: *mut XkbKeymap,
    state: *mut XkbStateRaw,
    modifiers: KeyModifiers,
    fallback_mods: FallbackMods,
}

impl Default for XkbState {
    fn default() -> Self {
        Self::new()
    }
}

impl XkbState {
    pub(crate) fn new() -> Self {
        Self {
            ctx: ptr::null_mut(),
            keymap: ptr::null_mut(),
            state: ptr::null_mut(),
            modifiers: KeyModifiers::default(),
            fallback_mods: FallbackMods::default(),
        }
    }

    pub(crate) fn modifiers(&self) -> KeyModifiers {
        self.modifiers
    }

    fn clear_keymap(&mut self) {
        let Some(fns) = xkb_fns() else {
            self.state = ptr::null_mut();
            self.keymap = ptr::null_mut();
            return;
        };
        if !self.state.is_null() {
            unsafe { (fns.state_unref)(self.state) };
            self.state = ptr::null_mut();
        }
        if !self.keymap.is_null() {
            unsafe { (fns.keymap_unref)(self.keymap) };
            self.keymap = ptr::null_mut();
        }
    }

    pub(crate) fn load_keymap_fd(&mut self, fd: OwnedFd, size: u32, format: KeymapFormat) {
        if format != KeymapFormat::XkbV1 || size == 0 {
            self.clear_keymap();
            return;
        }
        let Some(fns) = xkb_fns() else {
            return;
        };
        if self.ctx.is_null() {
            self.ctx = unsafe { (fns.context_new)(XKB_CONTEXT_NO_FLAGS) };
            if self.ctx.is_null() {
                return;
            }
        }
        let map_len = size as usize;
        let raw_fd = fd.as_raw_fd();
        let mut mapped = unsafe {
            libc::mmap(
                ptr::null_mut(),
                map_len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                raw_fd,
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            mapped = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    map_len,
                    libc::PROT_READ,
                    libc::MAP_SHARED,
                    raw_fd,
                    0,
                )
            };
        }
        if mapped == libc::MAP_FAILED {
            drop(fd);
            return;
        }
        drop(fd);

        let bytes = unsafe { std::slice::from_raw_parts(mapped.cast::<u8>(), map_len) };
        let mut text_len = bytes.len();
        while text_len > 0 && bytes[text_len - 1] == 0 {
            text_len -= 1;
        }

        let keymap = unsafe {
            (fns.keymap_new_from_buffer)(
                self.ctx,
                mapped.cast::<c_char>(),
                text_len,
                XKB_KEYMAP_FORMAT_TEXT_V1,
                XKB_KEYMAP_COMPILE_NO_FLAGS,
            )
        };
        unsafe { libc::munmap(mapped, map_len) };

        if keymap.is_null() {
            return;
        }
        let new_state = unsafe { (fns.state_new)(keymap) };
        if new_state.is_null() {
            unsafe { (fns.keymap_unref)(keymap) };
            return;
        }
        self.clear_keymap();
        self.keymap = keymap;
        self.state = new_state;
    }

    pub(crate) fn update_modifiers(
        &mut self,
        depressed: u32,
        latched: u32,
        locked: u32,
        group: u32,
    ) {
        let Some(fns) = xkb_fns() else {
            return;
        };
        if self.state.is_null() {
            return;
        }
        unsafe {
            (fns.state_update_mask)(self.state, depressed, latched, locked, 0, 0, group);
            let active = |name: &CStr| {
                (fns.state_mod_name_is_active)(self.state, name.as_ptr(), XKB_STATE_MODS_EFFECTIVE)
                    > 0
            };
            self.modifiers = KeyModifiers {
                shift: active(c"Shift"),
                ctrl: active(c"Control"),
                alt: active(c"Mod1"),
                logo: active(c"Mod4"),
            };
        }
    }

    pub(crate) fn update_fallback_modifier(&mut self, scancode: u32, pressed: bool) {
        self.fallback_mods.update(scancode, pressed);
        if self.state.is_null() {
            self.modifiers = self.fallback_mods.as_modifiers();
        }
    }

    pub(crate) fn clear_fallback_modifiers(&mut self) {
        self.fallback_mods.clear();
        if self.state.is_null() {
            self.modifiers = KeyModifiers::default();
        }
    }

    pub(crate) fn translate_key(&self, evdev_scancode: u32) -> (u32, Option<String>) {
        if !self.state.is_null()
            && let Some(fns) = xkb_fns()
        {
            let keycode = evdev_scancode.saturating_add(8);
            let keysym = unsafe { (fns.state_key_get_one_sym)(self.state, keycode) };
            let text = self.xkb_utf8(fns, keycode);
            return (keysym, text);
        }
        fallback_translate(evdev_scancode, self.modifiers)
    }

    fn xkb_utf8(&self, fns: &XkbFns, keycode: u32) -> Option<String> {
        let mut stack_buf = [0u8; 64];
        let n = unsafe {
            (fns.state_key_get_utf8)(
                self.state,
                keycode,
                stack_buf.as_mut_ptr().cast(),
                stack_buf.len(),
            )
        };
        if n <= 0 {
            return None;
        }
        let len = n.unsigned_abs() as usize;
        let raw = if len < stack_buf.len() {
            std::str::from_utf8(&stack_buf[..len]).ok()?.to_owned()
        } else {
            let mut heap_buf = vec![0u8; len + 1];
            let n2 = unsafe {
                (fns.state_key_get_utf8)(
                    self.state,
                    keycode,
                    heap_buf.as_mut_ptr().cast(),
                    heap_buf.len(),
                )
            };
            if n2 <= 0 {
                return None;
            }
            let len2 = (n2.unsigned_abs() as usize).min(heap_buf.len());
            std::str::from_utf8(&heap_buf[..len2]).ok()?.to_owned()
        };
        filter_control_chars(&raw)
    }
}

impl Drop for XkbState {
    fn drop(&mut self) {
        self.clear_keymap();
        if !self.ctx.is_null()
            && let Some(fns) = xkb_fns()
        {
            unsafe { (fns.context_unref)(self.ctx) };
            self.ctx = ptr::null_mut();
        }
    }
}
