use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::fd::{AsRawFd, OwnedFd};
use std::ptr;
use std::sync::OnceLock;

use wayland_client::protocol::wl_keyboard::KeymapFormat;

use super::KeyModifiers;
use super::xkb_compose::{ComposeFns, ComposeOutcome, XkbCompose};
use super::xkb_fallback::{FallbackMods, fallback_translate, is_modifier_scancode, read_xkb_utf8};

const XKB_CONTEXT_NO_FLAGS: u32 = 0;
const XKB_KEYMAP_FORMAT_TEXT_V1: u32 = 1;
const XKB_KEYMAP_COMPILE_NO_FLAGS: u32 = 0;
const XKB_STATE_MODS_EFFECTIVE: u32 = 1 << 3;

#[repr(C)]
pub(super) struct XkbContext {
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

struct XkbFns {
    context_new: unsafe extern "C" fn(u32) -> *mut XkbContext,
    context_unref: unsafe extern "C" fn(*mut XkbContext),
    keymap_new_from_buffer:
        unsafe extern "C" fn(*mut XkbContext, *const c_char, usize, u32, u32) -> *mut XkbKeymap,
    keymap_key_repeats: Option<unsafe extern "C" fn(*mut XkbKeymap, u32) -> c_int>,
    keymap_unref: unsafe extern "C" fn(*mut XkbKeymap),
    state_new: unsafe extern "C" fn(*mut XkbKeymap) -> *mut XkbStateRaw,
    state_unref: unsafe extern "C" fn(*mut XkbStateRaw),
    state_update_mask: unsafe extern "C" fn(*mut XkbStateRaw, u32, u32, u32, u32, u32, u32) -> u32,
    state_mod_name_is_active: unsafe extern "C" fn(*mut XkbStateRaw, *const c_char, u32) -> c_int,
    state_key_get_one_sym: unsafe extern "C" fn(*mut XkbStateRaw, u32) -> u32,
    state_key_get_utf8: unsafe extern "C" fn(*mut XkbStateRaw, u32, *mut c_char, usize) -> c_int,
    compose: Option<ComposeFns>,
}

static XKB_FNS: OnceLock<Option<XkbFns>> = OnceLock::new();

pub(super) fn load_sym<T>(handle: *mut c_void, name: &CStr) -> Option<T> {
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
                    keymap_key_repeats: load_sym(handle, c"xkb_keymap_key_repeats"),
                    keymap_unref: load_sym(handle, c"xkb_keymap_unref")?,
                    state_new: load_sym(handle, c"xkb_state_new")?,
                    state_unref: load_sym(handle, c"xkb_state_unref")?,
                    state_update_mask: load_sym(handle, c"xkb_state_update_mask")?,
                    state_mod_name_is_active: load_sym(handle, c"xkb_state_mod_name_is_active")?,
                    state_key_get_one_sym: load_sym(handle, c"xkb_state_key_get_one_sym")?,
                    state_key_get_utf8: load_sym(handle, c"xkb_state_key_get_utf8")?,
                    compose: ComposeFns::load(handle),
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
    compose: XkbCompose,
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
            compose: XkbCompose::new(),
            modifiers: KeyModifiers::default(),
            fallback_mods: FallbackMods::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn load_compose_table_for_test(&mut self, rules: &str) -> bool {
        let Some(fns) = xkb_fns() else {
            return false;
        };
        if self.ctx.is_null() {
            self.ctx = unsafe { (fns.context_new)(XKB_CONTEXT_NO_FLAGS) };
        }
        self.compose
            .load_table_from_buffer(fns.compose.as_ref(), self.ctx, rules.as_bytes())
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
        self.reset_compose();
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
        self.compose.ensure_init(fns.compose.as_ref(), self.ctx);
        let map_len = size as usize;
        let raw_fd = fd.as_raw_fd();
        let mapped = [libc::MAP_PRIVATE, libc::MAP_SHARED]
            .into_iter()
            .map(|flags| unsafe {
                libc::mmap(ptr::null_mut(), map_len, libc::PROT_READ, flags, raw_fd, 0)
            })
            .find(|&p| p != libc::MAP_FAILED);
        drop(fd);
        let Some(mapped) = mapped else {
            return;
        };

        let bytes = unsafe { std::slice::from_raw_parts(mapped.cast::<u8>(), map_len) };
        let text_len = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);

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

    pub(crate) fn sync_fallback_modifiers_from_enter(&mut self, keys_bytes: &[u8]) {
        self.clear_fallback_modifiers();
        for &chunk in keys_bytes.as_chunks::<4>().0 {
            self.update_fallback_modifier(u32::from_ne_bytes(chunk), true);
        }
    }

    pub(crate) fn key_repeats(&self, evdev_scancode: u32) -> bool {
        if !self.keymap.is_null()
            && let Some(key_repeats) = xkb_fns().and_then(|f| f.keymap_key_repeats)
        {
            return unsafe { key_repeats(self.keymap, evdev_scancode.saturating_add(8)) != 0 };
        }
        !is_modifier_scancode(evdev_scancode)
    }

    pub(crate) fn reset_compose(&mut self) {
        self.compose
            .reset(xkb_fns().and_then(|f| f.compose.as_ref()));
    }

    pub(crate) fn translate_key_press(&mut self, evdev_scancode: u32) -> (u32, Option<String>) {
        if !self.state.is_null()
            && let Some(fns) = xkb_fns()
        {
            let keycode = evdev_scancode.saturating_add(8);
            let keysym = unsafe { (fns.state_key_get_one_sym)(self.state, keycode) };
            if keysym != 0 && !is_modifier_scancode(evdev_scancode) {
                match self.compose.feed(fns.compose.as_ref(), keysym) {
                    ComposeOutcome::Consumed(text) => return (keysym, text),
                    ComposeOutcome::Nothing => {}
                }
            }
            let text = read_xkb_utf8(|buf, len| unsafe {
                (fns.state_key_get_utf8)(self.state, keycode, buf, len)
            });
            return (keysym, text);
        }
        fallback_translate(evdev_scancode, self.modifiers)
    }

    pub(crate) fn translate_key_release(&self, evdev_scancode: u32) -> u32 {
        if !self.state.is_null()
            && let Some(fns) = xkb_fns()
        {
            let keycode = evdev_scancode.saturating_add(8);
            return unsafe { (fns.state_key_get_one_sym)(self.state, keycode) };
        }
        fallback_translate(evdev_scancode, self.modifiers).0
    }
}

impl Drop for XkbState {
    fn drop(&mut self) {
        self.clear_keymap();
        if let Some(fns) = xkb_fns() {
            self.compose.destroy(fns.compose.as_ref());
            if !self.ctx.is_null() {
                unsafe { (fns.context_unref)(self.ctx) };
                self.ctx = ptr::null_mut();
            }
        }
    }
}
