use std::collections::VecDeque;
use std::sync::Mutex;

use jni::roblox::TextBoxCommand;
use jni::usagi::{Class, Env};
use jni_sys::{JNIEnv, jboolean, jclass, jint, jlong, jstring};
use linker::AndroidLoader;
use linker::window::WindowEvent;

use super::input_state::{InputAction, InputStateMachine};
use super::lookup_fn;

type MouseMoveFn = unsafe extern "C" fn(*mut JNIEnv, jclass, f32, f32, f32, f32);
type MouseButtonFn = unsafe extern "C" fn(*mut JNIEnv, jclass, f32, f32, jboolean, jint);
type MouseWheelFn = unsafe extern "C" fn(*mut JNIEnv, jclass, f32, f32, f32);
type MouseLockedCenterFn = unsafe extern "C" fn(*mut JNIEnv, jclass) -> jboolean;
type KeyEventFn = unsafe extern "C" fn(*mut JNIEnv, jclass, jboolean, jint, jint, jboolean);
type PassTextFn = unsafe extern "C" fn(*mut JNIEnv, jclass, jlong, jstring, jboolean, jint);
type SyncTextFn = unsafe extern "C" fn(*mut JNIEnv, jclass, jstring, jint);
type TextBoxHandleFn = unsafe extern "C" fn(*mut JNIEnv, jclass, jlong);

#[derive(Clone, Copy, Default)]
pub(super) struct InputFns {
    pub(super) pass_mouse_move: Option<MouseMoveFn>,
    pub(super) pass_mouse_button: Option<MouseButtonFn>,
    pub(super) pass_mouse_wheel: Option<MouseWheelFn>,
    pub(super) get_mouse_locked_center: Option<MouseLockedCenterFn>,
    pub(super) pass_key_event: Option<KeyEventFn>,
    pub(super) pass_text: Option<PassTextFn>,
    pub(super) sync_text: Option<SyncTextFn>,
    pub(super) return_pressed: Option<TextBoxHandleFn>,
    pub(super) release_focus: Option<TextBoxHandleFn>,
}

fn lookup_optional<T: Copy>(
    loader: &AndroidLoader,
    lib_idx: usize,
    name: &str,
    debug: bool,
) -> Option<T> {
    let res = unsafe { lookup_fn(loader, lib_idx, name) };
    if debug && let Err(ref err) = res {
        println!("[input] optional symbol unavailable ({name}): {err}");
    }
    res.ok()
}

impl InputFns {
    pub(super) fn resolve(loader: &AndroidLoader, lib_idx: usize, debug: bool) -> Self {
        Self {
            pass_mouse_move: lookup_optional(
                loader,
                lib_idx,
                "Java_com_roblox_engine_jni_NativeInputInterface_nativePassMouseMove",
                debug,
            ),
            pass_mouse_button: lookup_optional(
                loader,
                lib_idx,
                "Java_com_roblox_engine_jni_NativeInputInterface_nativePassMouseButton",
                debug,
            ),
            pass_mouse_wheel: lookup_optional(
                loader,
                lib_idx,
                "Java_com_roblox_engine_jni_NativeInputInterface_nativePassMouseWheel",
                debug,
            ),
            get_mouse_locked_center: lookup_optional(
                loader,
                lib_idx,
                "Java_com_roblox_engine_jni_NativeInputInterface_nativeGetMainWindowIsMouseLockedCenter",
                debug,
            ),
            pass_key_event: lookup_optional(
                loader,
                lib_idx,
                "Java_com_roblox_engine_jni_NativeGLInterface_nativePassKeyEvent",
                debug,
            ),
            pass_text: lookup_optional(
                loader,
                lib_idx,
                "Java_com_roblox_engine_jni_NativeGLInterface_nativePassText",
                debug,
            ),
            sync_text: lookup_optional(
                loader,
                lib_idx,
                "Java_com_roblox_engine_jni_NativeGLInterface_syncTextboxTextAndCursorPosition2",
                debug,
            ),
            return_pressed: lookup_optional(
                loader,
                lib_idx,
                "Java_com_roblox_engine_jni_NativeGLInterface_nativeReturnPressedFromOnScreenKeyboard",
                debug,
            ),
            release_focus: lookup_optional(
                loader,
                lib_idx,
                "Java_com_roblox_engine_jni_NativeGLInterface_nativeReleaseFocus",
                debug,
            ),
        }
    }
}

pub(super) struct InputBridge<'vm, 'env> {
    env: &'env Env<'vm>,
    raw_env: *mut JNIEnv,
    input_cls: Option<Class<'env>>,
    gl_cls: Option<Class<'env>>,
    fns: InputFns,
    state: InputStateMachine,
    debug: bool,
}

impl<'vm, 'env> InputBridge<'vm, 'env> {
    pub(super) fn resolve(
        env: &'env Env<'vm>,
        loader: &AndroidLoader,
        lib_idx: usize,
        debug: bool,
    ) -> Self {
        let input_cls = env
            .find_class("com/roblox/engine/jni/NativeInputInterface")
            .ok();
        let gl_cls = env
            .find_class("com/roblox/engine/jni/NativeGLInterface")
            .ok();
        let fns = InputFns::resolve(loader, lib_idx, debug);
        Self {
            env,
            raw_env: env.raw_jni_env().as_ptr(),
            input_cls,
            gl_cls,
            fns,
            state: InputStateMachine::default(),
            debug,
        }
    }

    pub(super) fn drain_textbox_commands(&mut self, queue: &Mutex<VecDeque<TextBoxCommand>>) {
        let Ok(mut guard) = queue.lock() else {
            return;
        };
        while let Some(cmd) = guard.pop_front() {
            if self.debug {
                log_textbox_command_redacted(&cmd);
            }
            self.state.apply_textbox_command(cmd);
        }
    }

    pub(super) fn handle_event(&mut self, event: &WindowEvent) {
        let mut actions = Vec::new();
        self.state.handle_window_event(event, &mut actions);
        for action in actions {
            self.dispatch_action(action);
        }
    }

    pub(super) fn query_pointer_lock_requested(&self) -> bool {
        if let (Some(f), Some(cls)) = (self.fns.get_mouse_locked_center, &self.input_cls) {
            unsafe { f(self.raw_env, cls.as_raw()) }
        } else {
            false
        }
    }

    pub(super) fn set_pointer_locked(&mut self, locked: bool) {
        self.state.set_pointer_locked(locked);
    }

    pub(super) fn text_input_session(&self) -> Option<u64> {
        self.state.text_input_session()
    }

    fn dispatch_action(&self, action: InputAction) {
        match action {
            InputAction::MouseMove { x, y, dx, dy } => {
                if let (Some(f), Some(cls)) = (self.fns.pass_mouse_move, &self.input_cls) {
                    unsafe { f(self.raw_env, cls.as_raw(), x, y, dx, dy) };
                }
            }
            InputAction::MouseButton {
                x,
                y,
                pressed,
                button,
            } => {
                if let (Some(f), Some(cls)) = (self.fns.pass_mouse_button, &self.input_cls) {
                    unsafe { f(self.raw_env, cls.as_raw(), x, y, pressed, button) };
                }
            }
            InputAction::MouseWheel { x, y, delta } => {
                if let (Some(f), Some(cls)) = (self.fns.pass_mouse_wheel, &self.input_cls) {
                    unsafe { f(self.raw_env, cls.as_raw(), x, y, delta) };
                }
            }
            InputAction::KeyEvent {
                pressed,
                scancode,
                keycode,
                repeat,
            } => {
                if let (Some(f), Some(cls)) = (self.fns.pass_key_event, &self.gl_cls) {
                    unsafe {
                        f(
                            self.raw_env,
                            cls.as_raw(),
                            pressed,
                            scancode,
                            keycode,
                            repeat,
                        );
                    };
                }
            }
            InputAction::SyncText { text, cursor_utf16 } => {
                if let (Some(f), Some(cls)) = (self.fns.sync_text, &self.gl_cls)
                    && let Ok(jstr) = self.env.new_string(&text)
                {
                    unsafe { f(self.raw_env, cls.as_raw(), jstr.as_raw(), cursor_utf16) };
                }
            }
            InputAction::PassText {
                textbox_ptr,
                text,
                enter_pressed,
                cursor_utf16,
            } => {
                if let (Some(f), Some(cls)) = (self.fns.pass_text, &self.gl_cls)
                    && let Ok(jstr) = self.env.new_string(&text)
                {
                    unsafe {
                        f(
                            self.raw_env,
                            cls.as_raw(),
                            textbox_ptr,
                            jstr.as_raw(),
                            enter_pressed,
                            cursor_utf16,
                        );
                    }
                }
            }
            InputAction::ReturnPressed { textbox_ptr } => {
                if let (Some(f), Some(cls)) = (self.fns.return_pressed, &self.gl_cls) {
                    unsafe { f(self.raw_env, cls.as_raw(), textbox_ptr) };
                }
            }
            InputAction::ReleaseFocus { textbox_ptr } => {
                if let (Some(f), Some(cls)) = (self.fns.release_focus, &self.gl_cls) {
                    unsafe { f(self.raw_env, cls.as_raw(), textbox_ptr) };
                }
            }
        }
    }
}

fn log_textbox_command_redacted(cmd: &TextBoxCommand) {
    match cmd {
        TextBoxCommand::Show {
            textbox_ptr,
            use_overlay,
            initial_text,
            selection_utf16,
            multiline,
            manual_focus_release,
            editable,
        } => println!(
            "[input] textbox cmd: Show(ptr=0x{textbox_ptr:x}, overlay={use_overlay}, len={}, sel={selection_utf16:?}, multiline={multiline}, manual_release={manual_focus_release}, editable={editable})",
            initial_text.len()
        ),
        TextBoxCommand::Hide => println!("[input] textbox cmd: Hide"),
        TextBoxCommand::LuaTextChanged {
            text,
            selection_utf16,
        } => println!(
            "[input] textbox cmd: LuaTextChanged(len={}, sel={selection_utf16:?})",
            text.len()
        ),
    }
}
