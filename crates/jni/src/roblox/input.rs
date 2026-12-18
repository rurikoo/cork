use std::collections::VecDeque;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use usagi::{Class, Env, Error, GlobalRef, Value};

use super::TextBoxCommand;

const SHOW_KEYBOARD_SIG: &str = "(JZ[BLcom/roblox/engine/jni/model/NativeTextBoxInfo;)V";
const TEXTBOX_INFO_CTORS: [&str; 2] = ["(FFFFFZIIIIIIZZZ)V", "(FFFFFZIIIIIIZZZFFFF)V"];
const TYPE_TEXT_FLAG_MULTI_LINE: i32 = 0x20000;

#[derive(Debug, Clone, Default)]
struct GameTextStateData {
    text: String,
    selection_start: i32,
    selection_end: i32,
    composing_start: i32,
    composing_end: i32,
}

#[derive(Default)]
struct GameTextInputBridge {
    active: bool,
    text: String,
    selection_utf16: Option<(usize, usize)>,
    multiline: bool,
}

fn normalize_selection_utf16(start: i32, end: i32) -> Option<(usize, usize)> {
    match (usize::try_from(start).ok(), usize::try_from(end).ok()) {
        (Some(a), Some(b)) => Some((a.min(b), a.max(b))),
        (None, Some(b)) => Some((b, b)),
        (Some(a), None) => Some((a, a)),
        (None, None) => None,
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct TextBoxMeta {
    pub multiline: bool,
    pub manual_focus_release: bool,
    pub editable: bool,
}

impl Default for TextBoxMeta {
    fn default() -> Self {
        Self {
            multiline: false,
            manual_focus_release: false,
            editable: true,
        }
    }
}

fn bool_arg(args: &[Value<'_>], idx: usize, default: bool) -> bool {
    match args.get(idx) {
        Some(Value::Boolean(v)) => *v,
        _ => default,
    }
}

fn int_arg(args: &[Value<'_>], idx: usize) -> i32 {
    match args.get(idx) {
        Some(Value::Int(v)) => *v,
        _ => 0,
    }
}

fn push_command(queue: &Arc<Mutex<VecDeque<TextBoxCommand>>>, cmd: TextBoxCommand) {
    if let Ok(mut guard) = queue.lock() {
        guard.push_back(cmd);
    }
}

fn clear_textbox_hide_flag(textbox_ptr: i64, hide_offset: &AtomicUsize) {
    let offset = hide_offset.load(Ordering::Acquire);
    if offset > 0
        && let Ok(base) = usize::try_from(textbox_ptr)
        && base > 0
    {
        // SAFETY: Roblox calls showKeyboard synchronously with the live RBX::TextBox*
        // right after setting its native-overlay hide byte to 1. Clearing it back to 0
        // lets Roblox's OpenGL renderer draw live text and the caret directly.
        let flag = ptr::with_exposed_provenance_mut::<u8>(base + offset);
        unsafe {
            if flag.read() == 1 {
                flag.write(0);
            }
        }
    }
}

fn handle_show_keyboard(
    queue: &Arc<Mutex<VecDeque<TextBoxCommand>>>,
    hide_offset: &AtomicUsize,
    args: &[Value<'_>],
) -> Result<(), Error> {
    let textbox_ptr = match args.first() {
        Some(Value::Long(ptr)) => *ptr,
        _ => 0,
    };
    clear_textbox_hide_flag(textbox_ptr, hide_offset);
    let use_overlay = match args.get(1) {
        Some(Value::Boolean(v)) => *v,
        _ => false,
    };
    let initial_text = match args.get(2) {
        Some(Value::Array(arr)) => {
            let bytes: Vec<u8> = arr
                .to_vec::<i8>()?
                .into_iter()
                .map(i8::cast_unsigned)
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        _ => String::new(),
    };
    let meta = match args.get(3) {
        Some(Value::Object(obj)) => obj
            .downcast_ref::<TextBoxMeta>()
            .copied()
            .unwrap_or_default(),
        _ => TextBoxMeta::default(),
    };
    push_command(
        queue,
        TextBoxCommand::Show {
            textbox_ptr,
            use_overlay,
            initial_text,
            selection_utf16: None,
            multiline: meta.multiline,
            manual_focus_release: meta.manual_focus_release,
            editable: meta.editable,
        },
    );
    Ok(())
}

fn handle_lua_text_changed(
    queue: &Arc<Mutex<VecDeque<TextBoxCommand>>>,
    args: &[Value<'_>],
) -> Result<(), Error> {
    let text = match args.first() {
        Some(Value::String(s)) => s.to_string_lossy()?,
        _ => String::new(),
    };
    push_command(
        queue,
        TextBoxCommand::LuaTextChanged {
            text,
            selection_utf16: None,
        },
    );
    Ok(())
}

fn register_meta_bool(
    cls: &Class<'_>,
    field: &str,
    get: fn(TextBoxMeta) -> bool,
) -> Result<(), Error> {
    cls.register_field_getter(field, "Z", move |_, this| {
        let m = this
            .downcast_ref::<TextBoxMeta>()
            .copied()
            .unwrap_or_default();
        Ok(Value::Boolean(get(m)))
    })
}

pub(super) fn register_types(env: &Env<'_>) -> Result<(), Error> {
    let cls = env.define_class("com/roblox/engine/jni/model/NativeTextBoxInfo")?;
    for sig in TEXTBOX_INFO_CTORS {
        let cls_global = cls.to_global();
        cls.register_constructor(sig, move |env, args| {
            let meta = TextBoxMeta {
                multiline: bool_arg(args, 5, false),
                manual_focus_release: bool_arg(args, 12, false),
                editable: bool_arg(args, 14, true),
            };
            let c = cls_global.as_class(env)?;
            env.new_object_with_data(&c, meta)
        })?;
    }
    register_meta_bool(&cls, "multiline", |m| m.multiline)?;
    register_meta_bool(&cls, "manualFocusRelease", |m| m.manual_focus_release)?;
    register_meta_bool(&cls, "editable", |m| m.editable)?;
    register_game_text_state(env)?;
    Ok(())
}

fn register_game_text_state(env: &Env<'_>) -> Result<(), Error> {
    let cls = env.define_class("com/google/androidgamesdk/gametextinput/State")?;
    let cls_global = cls.to_global();
    cls.register_constructor("(Ljava/lang/String;IIII)V", move |env, args| {
        let text = match args.first() {
            Some(Value::String(s)) => s.to_string_lossy()?,
            _ => String::new(),
        };
        let data = GameTextStateData {
            text,
            selection_start: int_arg(args, 1),
            selection_end: int_arg(args, 2),
            composing_start: int_arg(args, 3),
            composing_end: int_arg(args, 4),
        };
        let c = cls_global.as_class(env)?;
        env.new_object_with_data(&c, data)
    })?;
    cls.register_field_getter("text", "Ljava/lang/String;", |env, this| {
        let text = this
            .downcast_ref::<GameTextStateData>()
            .map_or("", |d| d.text.as_str());
        Ok(Value::String(env.new_string(text)?))
    })?;
    for (field, get) in [
        (
            "selectionStart",
            (|d: &GameTextStateData| d.selection_start) as fn(&GameTextStateData) -> i32,
        ),
        ("selectionEnd", |d| d.selection_end),
        ("composingRegionStart", |d| d.composing_start),
        ("composingRegionEnd", |d| d.composing_end),
    ] {
        cls.register_field_getter(field, "I", move |_, this| {
            let val = this.downcast_ref::<GameTextStateData>().map_or(0, get);
            Ok(Value::Int(val))
        })?;
    }
    Ok(())
}

pub(super) fn register_game_text_input(
    env: &Env<'_>,
    game_act_cls: &Class<'_>,
    textbox_commands: &Arc<Mutex<VecDeque<TextBoxCommand>>>,
) -> Result<GlobalRef, Error> {
    let bridge = Arc::new(Mutex::new(GameTextInputBridge::default()));

    let b = Arc::clone(&bridge);
    game_act_cls.register_method("setImeEditorInfoFields", "(III)V", move |_, _, args| {
        if let Ok(mut guard) = b.lock() {
            guard.multiline = (int_arg(args, 0) & TYPE_TEXT_FLAG_MULTI_LINE) != 0;
        }
        Ok(Value::Void)
    })?;

    let ic_cls = env.define_class("com/google/androidgamesdk/gametextinput/InputConnection")?;

    let b = Arc::clone(&bridge);
    let q = Arc::clone(textbox_commands);
    ic_cls.register_method(
        "setState",
        "(Lcom/google/androidgamesdk/gametextinput/State;)V",
        move |_, _, args| {
            let (text, selection_utf16) = match args.first() {
                Some(Value::Object(obj)) => obj
                    .downcast_ref::<GameTextStateData>()
                    .map(|d| {
                        (
                            d.text.clone(),
                            normalize_selection_utf16(d.selection_start, d.selection_end),
                        )
                    })
                    .unwrap_or_default(),
                _ => (String::new(), None),
            };
            let active = if let Ok(mut guard) = b.lock() {
                guard.text.clone_from(&text);
                guard.selection_utf16 = selection_utf16;
                guard.active
            } else {
                false
            };
            if active {
                push_command(
                    &q,
                    TextBoxCommand::LuaTextChanged {
                        text,
                        selection_utf16,
                    },
                );
            }
            Ok(Value::Void)
        },
    )?;

    let b = Arc::clone(&bridge);
    let q = Arc::clone(textbox_commands);
    ic_cls.register_method("setSoftKeyboardActive", "(ZI)V", move |_, _, args| {
        let active = bool_arg(args, 0, false);
        let (initial_text, selection_utf16, multiline) = b.lock().map_or_else(
            |_| (String::new(), None, false),
            |mut guard| {
                guard.active = active;
                (guard.text.clone(), guard.selection_utf16, guard.multiline)
            },
        );
        let cmd = if active {
            TextBoxCommand::Show {
                textbox_ptr: 0,
                use_overlay: false,
                initial_text,
                selection_utf16,
                multiline,
                manual_focus_release: false,
                editable: true,
            }
        } else {
            TextBoxCommand::Hide
        };
        push_command(&q, cmd);
        Ok(Value::Void)
    })?;

    ic_cls.register_method("restartInput", "()V", |_, _, _| Ok(Value::Void))?;
    env.alloc_object(&ic_cls).map(usagi::Object::into_global)
}

pub(super) fn register_callbacks(
    gl_java_cls: &Class<'_>,
    helper_cls: &Class<'_>,
    textbox_commands: &Arc<Mutex<VecDeque<TextBoxCommand>>>,
    textbox_hide_offset: &Arc<AtomicUsize>,
) -> Result<(), Error> {
    let q = Arc::clone(textbox_commands);
    let hide = Arc::clone(textbox_hide_offset);
    helper_cls.register_method(
        "gameActivity_showKeyboard",
        SHOW_KEYBOARD_SIG,
        move |_, _, args| {
            handle_show_keyboard(&q, &hide, args)?;
            Ok(Value::Void)
        },
    )?;
    let q = Arc::clone(textbox_commands);
    let hide = Arc::clone(textbox_hide_offset);
    gl_java_cls.register_static_method("showKeyboard", SHOW_KEYBOARD_SIG, move |_, args| {
        handle_show_keyboard(&q, &hide, args)?;
        Ok(Value::Void)
    })?;

    let q = Arc::clone(textbox_commands);
    helper_cls.register_method("gameActivity_hideKeyboard", "()V", move |_, _, _| {
        push_command(&q, TextBoxCommand::Hide);
        Ok(Value::Void)
    })?;
    let q = Arc::clone(textbox_commands);
    gl_java_cls.register_static_method("hideKeyboard", "()V", move |_, _| {
        push_command(&q, TextBoxCommand::Hide);
        Ok(Value::Void)
    })?;

    let q = Arc::clone(textbox_commands);
    helper_cls.register_method(
        "gameActivity_onLuaTextBoxChanged",
        "(Ljava/lang/String;)V",
        move |_, _, args| {
            handle_lua_text_changed(&q, args)?;
            Ok(Value::Void)
        },
    )?;
    let q = Arc::clone(textbox_commands);
    gl_java_cls.register_static_method(
        "onLuaTextBoxChangedCallback",
        "(Ljava/lang/String;)V",
        move |_, args| {
            handle_lua_text_changed(&q, args)?;
            Ok(Value::Void)
        },
    )?;

    helper_cls.register_method(
        "gameActivity_onLuaTextBoxPropertyChanged",
        "()V",
        |_, _, _| Ok(Value::Void),
    )?;
    gl_java_cls.register_static_method("onLuaTextBoxPropertyChangedCallback", "()V", |_, _| {
        Ok(Value::Void)
    })?;

    helper_cls.register_method(
        "gameActivity_onMotionEventListening",
        "(Ljava/lang/String;)V",
        |_, _, _| Ok(Value::Void),
    )?;
    gl_java_cls.register_static_method(
        "listenToMotionEvents",
        "(Ljava/lang/String;)V",
        |_, _| Ok(Value::Void),
    )?;

    Ok(())
}
