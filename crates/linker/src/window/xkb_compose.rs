use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr;

use super::xkb::{XkbContext, load_sym};
use super::xkb_fallback::read_xkb_utf8;

const XKB_COMPOSE_COMPILE_NO_FLAGS: u32 = 0;
#[cfg(test)]
const XKB_COMPOSE_FORMAT_TEXT_V1: u32 = 1;
const XKB_COMPOSE_STATE_NO_FLAGS: u32 = 0;
const XKB_COMPOSE_COMPOSING: u32 = 1;
const XKB_COMPOSE_COMPOSED: u32 = 2;
const XKB_COMPOSE_CANCELLED: u32 = 3;

#[repr(C)]
struct XkbComposeTable {
    _opaque: [u8; 0],
}

#[repr(C)]
struct XkbComposeState {
    _opaque: [u8; 0],
}

type ComposeTableNewFromLocaleFn =
    unsafe extern "C" fn(*mut XkbContext, *const c_char, u32) -> *mut XkbComposeTable;
#[cfg(test)]
type ComposeTableNewFromBufferFn = unsafe extern "C" fn(
    *mut XkbContext,
    *const c_char,
    usize,
    *const c_char,
    u32,
    u32,
) -> *mut XkbComposeTable;
type ComposeTableUnrefFn = unsafe extern "C" fn(*mut XkbComposeTable);
type ComposeStateNewFn = unsafe extern "C" fn(*mut XkbComposeTable, u32) -> *mut XkbComposeState;
type ComposeStateUnrefFn = unsafe extern "C" fn(*mut XkbComposeState);
type ComposeStateFeedFn = unsafe extern "C" fn(*mut XkbComposeState, u32) -> u32;
type ComposeStateGetStatusFn = unsafe extern "C" fn(*mut XkbComposeState) -> u32;
type ComposeStateGetUtf8Fn =
    unsafe extern "C" fn(*mut XkbComposeState, *mut c_char, usize) -> c_int;
type ComposeStateResetFn = unsafe extern "C" fn(*mut XkbComposeState);

pub(super) struct ComposeFns {
    table_new_from_locale: ComposeTableNewFromLocaleFn,
    #[cfg(test)]
    table_new_from_buffer: Option<ComposeTableNewFromBufferFn>,
    table_unref: ComposeTableUnrefFn,
    state_new: ComposeStateNewFn,
    state_unref: ComposeStateUnrefFn,
    state_feed: ComposeStateFeedFn,
    state_get_status: ComposeStateGetStatusFn,
    state_get_utf8: ComposeStateGetUtf8Fn,
    state_reset: ComposeStateResetFn,
}

impl ComposeFns {
    pub(super) fn load(handle: *mut c_void) -> Option<Self> {
        Some(Self {
            table_new_from_locale: load_sym(handle, c"xkb_compose_table_new_from_locale")?,
            #[cfg(test)]
            table_new_from_buffer: load_sym(handle, c"xkb_compose_table_new_from_buffer"),
            table_unref: load_sym(handle, c"xkb_compose_table_unref")?,
            state_new: load_sym(handle, c"xkb_compose_state_new")?,
            state_unref: load_sym(handle, c"xkb_compose_state_unref")?,
            state_feed: load_sym(handle, c"xkb_compose_state_feed")?,
            state_get_status: load_sym(handle, c"xkb_compose_state_get_status")?,
            state_get_utf8: load_sym(handle, c"xkb_compose_state_get_utf8")?,
            state_reset: load_sym(handle, c"xkb_compose_state_reset")?,
        })
    }
}

pub(super) enum ComposeOutcome {
    Nothing,
    Consumed(Option<String>),
}

pub(super) struct XkbCompose {
    table: *mut XkbComposeTable,
    state: *mut XkbComposeState,
}

impl XkbCompose {
    pub(super) fn new() -> Self {
        Self {
            table: ptr::null_mut(),
            state: ptr::null_mut(),
        }
    }

    #[cfg(test)]
    pub(super) fn load_table_from_buffer(
        &mut self,
        fns: Option<&ComposeFns>,
        ctx: *mut XkbContext,
        rules: &[u8],
    ) -> bool {
        let Some(fns) = fns else {
            return false;
        };
        let Some(new_from_buf) = fns.table_new_from_buffer else {
            return false;
        };
        if ctx.is_null() {
            return false;
        }
        let table = unsafe {
            new_from_buf(
                ctx,
                rules.as_ptr().cast::<c_char>(),
                rules.len(),
                c"C".as_ptr(),
                XKB_COMPOSE_FORMAT_TEXT_V1,
                XKB_COMPOSE_COMPILE_NO_FLAGS,
            )
        };
        if table.is_null() {
            return false;
        }
        let state = unsafe { (fns.state_new)(table, XKB_COMPOSE_STATE_NO_FLAGS) };
        if state.is_null() {
            unsafe { (fns.table_unref)(table) };
            return false;
        }
        self.destroy(Some(fns));
        self.table = table;
        self.state = state;
        true
    }

    pub(super) fn ensure_init(&mut self, fns: Option<&ComposeFns>, ctx: *mut XkbContext) {
        if !self.state.is_null() || ctx.is_null() {
            return;
        }
        let Some(fns) = fns else {
            return;
        };
        let table = locale_candidates().into_iter().find_map(|locale| {
            let ptr = unsafe {
                (fns.table_new_from_locale)(ctx, locale.as_ptr(), XKB_COMPOSE_COMPILE_NO_FLAGS)
            };
            (!ptr.is_null()).then_some(ptr)
        });
        let Some(table) = table else {
            return;
        };
        let state = unsafe { (fns.state_new)(table, XKB_COMPOSE_STATE_NO_FLAGS) };
        if state.is_null() {
            unsafe { (fns.table_unref)(table) };
            return;
        }
        self.table = table;
        self.state = state;
    }

    pub(super) fn feed(&mut self, fns: Option<&ComposeFns>, keysym: u32) -> ComposeOutcome {
        let Some(fns) = fns else {
            return ComposeOutcome::Nothing;
        };
        if self.state.is_null() || keysym == 0 {
            return ComposeOutcome::Nothing;
        }
        unsafe {
            (fns.state_feed)(self.state, keysym);
            match (fns.state_get_status)(self.state) {
                XKB_COMPOSE_COMPOSING => ComposeOutcome::Consumed(None),
                XKB_COMPOSE_CANCELLED => {
                    (fns.state_reset)(self.state);
                    ComposeOutcome::Consumed(None)
                }
                XKB_COMPOSE_COMPOSED => {
                    let text = read_xkb_utf8(|buf, len| (fns.state_get_utf8)(self.state, buf, len));
                    (fns.state_reset)(self.state);
                    ComposeOutcome::Consumed(text)
                }
                _ => ComposeOutcome::Nothing,
            }
        }
    }

    pub(super) fn reset(&mut self, fns: Option<&ComposeFns>) {
        if !self.state.is_null()
            && let Some(fns) = fns
        {
            unsafe { (fns.state_reset)(self.state) };
        }
    }

    pub(super) fn destroy(&mut self, fns: Option<&ComposeFns>) {
        if let Some(fns) = fns {
            if !self.state.is_null() {
                unsafe { (fns.state_unref)(self.state) };
            }
            if !self.table.is_null() {
                unsafe { (fns.table_unref)(self.table) };
            }
        }
        self.state = ptr::null_mut();
        self.table = ptr::null_mut();
    }
}

fn locale_candidates() -> Vec<CString> {
    let mut out = Vec::with_capacity(5);
    for var in ["LC_ALL", "LC_CTYPE", "LANG"] {
        if let Ok(val) = std::env::var(var)
            && !val.is_empty()
            && let Ok(c) = CString::new(val)
        {
            out.push(c);
        }
    }
    out.push(c"en_US.UTF-8".to_owned());
    out.push(c"C".to_owned());
    out
}
