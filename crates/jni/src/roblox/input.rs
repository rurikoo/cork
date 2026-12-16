use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use usagi::{Class, Env, Error, Value};

use super::TextBoxCommand;

const SHOW_KEYBOARD_SIG: &str = "(JZ[BLcom/roblox/engine/jni/model/NativeTextBoxInfo;)V";
const TEXTBOX_INFO_CTORS: [&str; 2] = ["(FFFFFZIIIIIIZZZ)V", "(FFFFFZIIIIIIZZZFFFF)V"];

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

fn push_command(queue: &Arc<Mutex<VecDeque<TextBoxCommand>>>, cmd: TextBoxCommand) {
    if let Ok(mut guard) = queue.lock() {
        guard.push_back(cmd);
    }
}

fn handle_show_keyboard(
    queue: &Arc<Mutex<VecDeque<TextBoxCommand>>>,
    args: &[Value<'_>],
) -> Result<(), Error> {
    let textbox_ptr = match args.first() {
        Some(Value::Long(ptr)) => *ptr,
        _ => 0,
    };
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
    push_command(queue, TextBoxCommand::LuaTextChanged(text));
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
    Ok(())
}

pub(super) fn register_callbacks(
    gl_java_cls: &Class<'_>,
    helper_cls: &Class<'_>,
    textbox_commands: &Arc<Mutex<VecDeque<TextBoxCommand>>>,
) -> Result<(), Error> {
    let q = Arc::clone(textbox_commands);
    helper_cls.register_method(
        "gameActivity_showKeyboard",
        SHOW_KEYBOARD_SIG,
        move |_, _, args| {
            handle_show_keyboard(&q, args)?;
            Ok(Value::Void)
        },
    )?;
    let q = Arc::clone(textbox_commands);
    gl_java_cls.register_static_method("showKeyboard", SHOW_KEYBOARD_SIG, move |_, args| {
        handle_show_keyboard(&q, args)?;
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
