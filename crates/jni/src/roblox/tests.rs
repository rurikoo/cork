use std::path::PathBuf;
use std::sync::Arc;

use super::input::TextBoxMeta;
use super::{RobloxConfig, TextBoxCommand, setup_roblox_jni};
use crate::{JniVm, WindowMetrics};

fn test_config(metrics: Arc<WindowMetrics>) -> RobloxConfig {
    RobloxConfig {
        files_dir: PathBuf::from("/tmp/files"),
        cache_dir: PathBuf::from("/tmp/cache"),
        external_dir: PathBuf::from("/tmp/ext"),
        assets_dir: PathBuf::from("/tmp/assets"),
        base_url: "https://www.roblox.com/".to_string(),
        roblox_version: "2.749.1427".to_string(),
        package_name: "com.roblox.client".to_string(),
        abi: "x86_64".to_string(),
        metrics,
    }
}

fn int_field(cls: &usagi::Class<'_>, obj: &usagi::Object<'_>, name: &str) -> i32 {
    let usagi::Output::Int(v) = cls.field(name, "I").unwrap().get(Some(obj)).unwrap() else {
        panic!("expected int field {name}");
    };
    v
}

fn float_field(cls: &usagi::Class<'_>, obj: &usagi::Object<'_>, name: &str) -> f32 {
    let usagi::Output::Float(v) = cls.field(name, "F").unwrap().get(Some(obj)).unwrap() else {
        panic!("expected float field {name}");
    };
    v
}

fn bool_field(cls: &usagi::Class<'_>, obj: &usagi::Object<'_>, name: &str) -> bool {
    let usagi::Output::Boolean(v) = cls.field(name, "Z").unwrap().get(Some(obj)).unwrap() else {
        panic!("expected bool field {name}");
    };
    v
}

fn textbox_info_args(meta: TextBoxMeta, extra_floats: bool) -> Vec<usagi::Value<'static>> {
    use usagi::Value::{Boolean, Float, Int};
    let mut args = vec![
        Float(0.0),
        Float(0.0),
        Float(100.0),
        Float(30.0),
        Float(14.0),
        Boolean(meta.multiline),
        Int(0),
        Int(0),
        Int(0),
        Int(0),
        Int(0),
        Int(0),
        Boolean(meta.manual_focus_release),
        Boolean(false),
        Boolean(meta.editable),
    ];
    if extra_floats {
        args.extend([const { Float(0.0) }; 4]);
    }
    args
}

#[test]
fn setup_roblox_jni_wires_classloader_and_build() {
    let vm = JniVm::new().expect("usagi VM init");
    let cfg = test_config(Arc::new(WindowMetrics::headless_default()));
    let handles = setup_roblox_jni(vm.vm(), &cfg).expect("setup_roblox_jni");
    let env = vm.env().expect("env");
    let ver = env.find_class("android/os/Build$VERSION").unwrap();
    let sdk = ver.static_field("SDK_INT", "I").unwrap().get(None).unwrap();
    assert!(matches!(sdk, usagi::Output::Int(35)));

    let build_cls = env.find_class("android/os/Build").unwrap();
    let usagi::Output::String(Some(cpu_abi)) = build_cls
        .static_field("CPU_ABI", "Ljava/lang/String;")
        .unwrap()
        .get(None)
        .unwrap()
    else {
        panic!("expected CPU_ABI string");
    };
    assert_eq!(cpu_abi.to_string_lossy().unwrap(), "x86_64");

    let act = handles.activity.as_object(&env).unwrap();
    let ctx_cls = env.find_class("android/content/Context").unwrap();
    let get_cl = ctx_cls
        .method("getClassLoader", "()Ljava/lang/ClassLoader;")
        .unwrap();
    let usagi::Output::Object(Some(cl)) = get_cl.call(Some(&act), &[]).unwrap() else {
        panic!("expected non-null ClassLoader object");
    };
    let cl_cls = env.find_class("java/lang/ClassLoader").unwrap();
    let load_cls = cl_cls
        .method("loadClass", "(Ljava/lang/String;)Ljava/lang/Class;")
        .unwrap();
    let name = env
        .new_string("com.roblox.platform.util.DeviceUtils")
        .unwrap();
    let loaded = load_cls
        .call(Some(&cl), &[usagi::Value::String(name)])
        .unwrap();
    assert!(matches!(
        loaded,
        usagi::Output::Class(Some(_)) | usagi::Output::Object(Some(_))
    ));

    let get_app_ctx = ctx_cls
        .method("getApplicationContext", "()Landroid/content/Context;")
        .unwrap();
    assert!(matches!(
        get_app_ctx.call(Some(&act), &[]).unwrap(),
        usagi::Output::Object(Some(_))
    ));

    let cfg_obj = handles.configuration.as_object(&env).unwrap();
    let cfg_cls = env.find_class("android/content/res/Configuration").unwrap();
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "screenWidthDp"), 640);
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "screenHeightDp"), 360);

    let init_obj = handles.init_params.as_object(&env).unwrap();
    let init_cls = env
        .find_class("com/roblox/engine/jni/autovalue/InitParams")
        .unwrap();
    let usagi::Output::String(Some(ua)) = init_cls
        .method("userAgent", "()Ljava/lang/String;")
        .unwrap()
        .call(Some(&init_obj), &[])
        .unwrap()
    else {
        panic!("expected userAgent string");
    };
    assert_eq!(
        ua.to_string_lossy().unwrap(),
        "Roblox/AndroidApp/2.749.1427 (Android 15)"
    );

    for (class_name, obj) in [
        (
            "com/roblox/engine/jni/model/DeviceParams",
            handles.device_params.as_object(&env).unwrap(),
        ),
        (
            "com/roblox/engine/jni/model/DeviceStaticParams",
            handles.device_static_params.as_object(&env).unwrap(),
        ),
    ] {
        let cls = env.find_class(class_name).unwrap();
        let usagi::Output::String(Some(os_ver)) = cls
            .field("osVersion", "Ljava/lang/String;")
            .unwrap()
            .get(Some(&obj))
            .unwrap()
        else {
            panic!("expected {class_name}.osVersion string");
        };
        assert_eq!(os_ver.to_string_lossy().unwrap(), "35");
    }
}

#[test]
fn window_metrics_updates_jni_getters_live() {
    let vm = JniVm::new().expect("usagi VM init");
    let metrics = Arc::new(WindowMetrics::headless_default());
    let cfg = test_config(Arc::clone(&metrics));
    let handles = setup_roblox_jni(vm.vm(), &cfg).expect("setup_roblox_jni");
    let env = vm.env().expect("env");

    assert!(metrics.update(900, 1500, 1.5));

    let res_cls = env.find_class("android/content/res/Resources").unwrap();
    let ctx_cls = env.find_class("android/content/Context").unwrap();
    let act = handles.activity.as_object(&env).unwrap();
    let usagi::Output::Object(Some(res_obj)) = ctx_cls
        .method("getResources", "()Landroid/content/res/Resources;")
        .unwrap()
        .call(Some(&act), &[])
        .unwrap()
    else {
        panic!("expected Resources object");
    };
    let usagi::Output::Object(Some(dm_obj)) = res_cls
        .method("getDisplayMetrics", "()Landroid/util/DisplayMetrics;")
        .unwrap()
        .call(Some(&res_obj), &[])
        .unwrap()
    else {
        panic!("expected DisplayMetrics object");
    };

    let dm_cls = env.find_class("android/util/DisplayMetrics").unwrap();
    assert_eq!(int_field(&dm_cls, &dm_obj, "widthPixels"), 900);
    assert_eq!(int_field(&dm_cls, &dm_obj, "heightPixels"), 1500);
    assert_eq!(int_field(&dm_cls, &dm_obj, "densityDpi"), 240);
    assert!((float_field(&dm_cls, &dm_obj, "density") - 1.5).abs() < f32::EPSILON);
    assert!((float_field(&dm_cls, &dm_obj, "scaledDensity") - 1.5).abs() < f32::EPSILON);
    assert!((float_field(&dm_cls, &dm_obj, "xdpi") - 240.0).abs() < f32::EPSILON);
    assert!((float_field(&dm_cls, &dm_obj, "ydpi") - 240.0).abs() < f32::EPSILON);

    let cfg_obj = handles.configuration.as_object(&env).unwrap();
    let cfg_cls = env.find_class("android/content/res/Configuration").unwrap();
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "orientation"), 1);
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "densityDpi"), 240);
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "screenWidthDp"), 600);
    assert_eq!(int_field(&cfg_cls, &cfg_obj, "screenHeightDp"), 1000);

    let dp_obj = handles.device_params.as_object(&env).unwrap();
    let dp_cls = env
        .find_class("com/roblox/engine/jni/model/DeviceParams")
        .unwrap();
    assert_eq!(
        int_field(&dp_cls, &dp_obj, "displayPhysicalWidthPixels"),
        900
    );
    assert_eq!(
        int_field(&dp_cls, &dp_obj, "displayPhysicalHeightPixels"),
        1500
    );
    let usagi::Output::String(Some(res_str)) = dp_cls
        .field("displayResolution", "Ljava/lang/String;")
        .unwrap()
        .get(Some(&dp_obj))
        .unwrap()
    else {
        panic!("expected displayResolution string");
    };
    assert_eq!(res_str.to_string_lossy().unwrap(), "900x1500");

    let pp_obj = handles.platform_params.as_object(&env).unwrap();
    let pp_cls = env
        .find_class("com/roblox/engine/jni/model/PlatformParams")
        .unwrap();
    assert!((float_field(&pp_cls, &pp_obj, "dpiScale") - 1.5).abs() < f32::EPSILON);
}

#[test]
fn input_classes_configuration_and_textbox_callbacks() {
    use usagi::Value::{Array, Boolean, Long, Null, Object, String as JStr};

    let vm = JniVm::new().expect("usagi VM init");
    let cfg = test_config(Arc::new(WindowMetrics::headless_default()));
    let handles = setup_roblox_jni(vm.vm(), &cfg).expect("setup_roblox_jni");
    let env = vm.env().expect("env");

    for cls in [
        "com/roblox/engine/jni/NativeGLInterface",
        "com/roblox/engine/jni/NativeInputInterface",
    ] {
        assert!(env.find_class(cls).is_ok(), "missing {cls}");
    }

    let cfg_obj = handles.configuration.as_object(&env).unwrap();
    let cfg_cls = env.find_class("android/content/res/Configuration").unwrap();
    for (field, expected) in [
        ("keyboard", 2),
        ("keyboardHidden", 1),
        ("hardKeyboardHidden", 1),
        ("touchscreen", 1),
        ("navigation", 1),
    ] {
        assert_eq!(int_field(&cfg_cls, &cfg_obj, field), expected);
    }

    let info_cls = env
        .find_class("com/roblox/engine/jni/model/NativeTextBoxInfo")
        .unwrap();
    let m15 = TextBoxMeta {
        multiline: true,
        manual_focus_release: false,
        editable: true,
    };
    let info15 = env
        .new_object(
            &info_cls,
            "(FFFFFZIIIIIIZZZ)V",
            &textbox_info_args(m15, false),
        )
        .unwrap();
    assert!(bool_field(&info_cls, &info15, "multiline"));
    assert!(!bool_field(&info_cls, &info15, "manualFocusRelease"));
    assert!(bool_field(&info_cls, &info15, "editable"));

    let m19 = TextBoxMeta {
        multiline: false,
        manual_focus_release: true,
        editable: false,
    };
    let info19 = env
        .new_object(
            &info_cls,
            "(FFFFFZIIIIIIZZZFFFF)V",
            &textbox_info_args(m19, true),
        )
        .unwrap();
    assert!(!bool_field(&info_cls, &info19, "multiline"));
    assert!(bool_field(&info_cls, &info19, "manualFocusRelease"));
    assert!(!bool_field(&info_cls, &info19, "editable"));

    let show_sig = "(JZ[BLcom/roblox/engine/jni/model/NativeTextBoxInfo;)V";
    let str_sig = "(Ljava/lang/String;)V";
    let utf8 = |s: &str| {
        let bytes: Vec<i8> = s.bytes().map(u8::cast_signed).collect();
        Array(env.new_primitive_array_from_slice(&bytes).unwrap())
    };
    let helper = handles.native_helper.as_object(&env).unwrap();
    let h_cls = env
        .find_class("com/roblox/client/startup/NativeHelper")
        .unwrap();
    let gl_cls = env
        .find_class("com/roblox/engine/jni/NativeGLJavaInterface")
        .unwrap();

    let h_call = |n, s, a: &[usagi::Value<'_>]| {
        h_cls.method(n, s).unwrap().call(Some(&helper), a).unwrap();
    };
    let gl_call = |n, s, a: &[usagi::Value<'_>]| {
        gl_cls.static_method(n, s).unwrap().call(None, a).unwrap();
    };
    let jstr = |s| JStr(env.new_string(s).unwrap());

    h_call(
        "gameActivity_showKeyboard",
        show_sig,
        &[
            Long(0x1234),
            Boolean(true),
            utf8("café 日本語"),
            Object(info15),
        ],
    );
    h_call(
        "gameActivity_onLuaTextBoxChanged",
        str_sig,
        &[jstr("updated 1")],
    );
    h_call("gameActivity_onLuaTextBoxPropertyChanged", "()V", &[]);
    h_call(
        "gameActivity_onMotionEventListening",
        str_sig,
        &[jstr("gyro")],
    );
    h_call("gameActivity_hideKeyboard", "()V", &[]);

    gl_call(
        "showKeyboard",
        show_sig,
        &[Long(0x5678), Boolean(false), utf8("héllo"), Object(info19)],
    );
    gl_call(
        "showKeyboard",
        show_sig,
        &[Long(0x9abc), Boolean(false), Null, Null],
    );
    gl_call("onLuaTextBoxChangedCallback", str_sig, &[jstr("updated 2")]);
    gl_call("onLuaTextBoxPropertyChangedCallback", "()V", &[]);
    gl_call("listenToMotionEvents", str_sig, &[jstr("accel")]);
    gl_call("hideKeyboard", "()V", &[]);

    let cmds: Vec<TextBoxCommand> = handles.textbox_commands.lock().unwrap().drain(..).collect();
    assert_eq!(
        cmds,
        vec![
            TextBoxCommand::Show {
                textbox_ptr: 0x1234,
                use_overlay: true,
                initial_text: "café 日本語".to_string(),
                selection_utf16: None,
                multiline: true,
                manual_focus_release: false,
                editable: true,
            },
            TextBoxCommand::LuaTextChanged {
                text: "updated 1".to_string(),
                selection_utf16: None,
            },
            TextBoxCommand::Hide,
            TextBoxCommand::Show {
                textbox_ptr: 0x5678,
                use_overlay: false,
                initial_text: "héllo".to_string(),
                selection_utf16: None,
                multiline: false,
                manual_focus_release: true,
                editable: false,
            },
            TextBoxCommand::Show {
                textbox_ptr: 0x9abc,
                use_overlay: false,
                initial_text: String::new(),
                selection_utf16: None,
                multiline: false,
                manual_focus_release: false,
                editable: true,
            },
            TextBoxCommand::LuaTextChanged {
                text: "updated 2".to_string(),
                selection_utf16: None,
            },
            TextBoxCommand::Hide,
        ]
    );
}

#[test]
fn string_get_bytes_works_via_raw_jni_env() {
    let vm = JniVm::new().expect("usagi VM init");
    let cfg = test_config(Arc::new(WindowMetrics::headless_default()));
    let _handles = setup_roblox_jni(vm.vm(), &cfg).expect("setup_roblox_jni");
    let env = vm.env().expect("env");
    let raw_env = env.raw_jni_env().as_ptr();

    for sample in ["", "hello_roblox", "café 日本語"] {
        let jstr = env.new_string(sample).unwrap();
        let utf8 = env.new_string("UTF-8").unwrap();
        let bytes = unsafe {
            let vtbl = &**raw_env;
            let cls = (vtbl.v1_1.GetObjectClass)(raw_env, jstr.as_raw().cast());
            assert!(!cls.is_null(), "GetObjectClass returned null");
            let mid = (vtbl.v1_1.GetMethodID)(
                raw_env,
                cls,
                c"getBytes".as_ptr(),
                c"(Ljava/lang/String;)[B".as_ptr(),
            );
            assert!(!mid.is_null(), "GetMethodID(getBytes) returned null");
            let arr =
                (vtbl.v1_1.CallObjectMethod)(raw_env, jstr.as_raw().cast(), mid, utf8.as_raw());
            assert!(!arr.is_null(), "CallObjectMethod(getBytes) returned null");
            let len = usize::try_from((vtbl.v1_1.GetArrayLength)(raw_env, arr)).unwrap();
            assert_eq!(len, sample.len());
            let elems = (vtbl.v1_1.GetByteArrayElements)(raw_env, arr, std::ptr::null_mut());
            let out = if len > 0 {
                assert!(!elems.is_null());
                std::slice::from_raw_parts(elems.cast::<u8>(), len).to_vec()
            } else {
                Vec::new()
            };
            if !elems.is_null() {
                (vtbl.v1_1.ReleaseByteArrayElements)(raw_env, arr, elems, jni_sys::JNI_ABORT);
            }
            out
        };
        assert_eq!(bytes, sample.as_bytes());
    }

    let str_cls = env.find_class("java/lang/String").unwrap();
    let sample = env.new_string("abc").unwrap();
    let usagi::Output::Array(Some(arr)) = str_cls
        .method("getBytes", "()[B")
        .unwrap()
        .call(Some(sample.as_object()), &[])
        .unwrap()
    else {
        panic!("expected byte array from getBytes()");
    };
    let bytes: Vec<u8> = arr
        .to_vec::<i8>()
        .unwrap()
        .into_iter()
        .map(i8::cast_unsigned)
        .collect();
    assert_eq!(bytes, b"abc");
}

#[test]
fn game_text_input_state_and_input_connection_emit_textbox_commands() {
    use usagi::Value::{Boolean, Int, Object, String as JStr};

    let vm = JniVm::new().expect("usagi VM init");
    let cfg = test_config(Arc::new(WindowMetrics::headless_default()));
    let handles = setup_roblox_jni(vm.vm(), &cfg).expect("setup_roblox_jni");
    let env = vm.env().expect("env");

    let state_cls = env
        .find_class("com/google/androidgamesdk/gametextinput/State")
        .unwrap();
    let state = env
        .new_object(
            &state_cls,
            "(Ljava/lang/String;IIII)V",
            &[
                JStr(env.new_string("abcd").unwrap()),
                Int(1),
                Int(1),
                Int(-1),
                Int(-1),
            ],
        )
        .unwrap();
    let usagi::Output::String(Some(state_text)) = state_cls
        .field("text", "Ljava/lang/String;")
        .unwrap()
        .get(Some(&state))
        .unwrap()
    else {
        panic!("expected State.text string");
    };
    assert_eq!(state_text.to_string_lossy().unwrap(), "abcd");
    assert_eq!(int_field(&state_cls, &state, "selectionStart"), 1);
    assert_eq!(int_field(&state_cls, &state, "selectionEnd"), 1);
    assert_eq!(int_field(&state_cls, &state, "composingRegionStart"), -1);
    assert_eq!(int_field(&state_cls, &state, "composingRegionEnd"), -1);

    let game_act_cls = env
        .find_class("com/google/androidgamesdk/GameActivity")
        .unwrap();
    let act = handles.activity.as_object(&env).unwrap();
    game_act_cls
        .method("setImeEditorInfoFields", "(III)V")
        .unwrap()
        .call(Some(&act), &[Int(0x0002_0001), Int(0), Int(0x0200_0000)])
        .unwrap();

    let ic_cls = env
        .find_class("com/google/androidgamesdk/gametextinput/InputConnection")
        .unwrap();
    let ic = handles.input_connection.as_object(&env).unwrap();
    ic_cls
        .method(
            "setState",
            "(Lcom/google/androidgamesdk/gametextinput/State;)V",
        )
        .unwrap()
        .call(Some(&ic), &[Object(state)])
        .unwrap();
    ic_cls
        .method("setSoftKeyboardActive", "(ZI)V")
        .unwrap()
        .call(Some(&ic), &[Boolean(true), Int(0)])
        .unwrap();

    let state2 = env
        .new_object(
            &state_cls,
            "(Ljava/lang/String;IIII)V",
            &[
                JStr(env.new_string("lua-updated").unwrap()),
                Int(11),
                Int(11),
                Int(-1),
                Int(-1),
            ],
        )
        .unwrap();
    ic_cls
        .method(
            "setState",
            "(Lcom/google/androidgamesdk/gametextinput/State;)V",
        )
        .unwrap()
        .call(Some(&ic), &[Object(state2)])
        .unwrap();
    ic_cls
        .method("restartInput", "()V")
        .unwrap()
        .call(Some(&ic), &[])
        .unwrap();
    ic_cls
        .method("setSoftKeyboardActive", "(ZI)V")
        .unwrap()
        .call(Some(&ic), &[Boolean(false), Int(0)])
        .unwrap();

    let cmds: Vec<TextBoxCommand> = handles.textbox_commands.lock().unwrap().drain(..).collect();
    assert_eq!(
        cmds,
        vec![
            TextBoxCommand::Show {
                textbox_ptr: 0,
                use_overlay: false,
                initial_text: "abcd".to_string(),
                selection_utf16: Some((1, 1)),
                multiline: true,
                manual_focus_release: false,
                editable: true,
            },
            TextBoxCommand::LuaTextChanged {
                text: "lua-updated".to_string(),
                selection_utf16: Some((11, 11)),
            },
            TextBoxCommand::Hide,
        ]
    );
}

#[test]
fn show_keyboard_clears_textbox_native_overlay_hide_flag() {
    use std::sync::atomic::Ordering;
    use usagi::Value::{Boolean, Long, Null};

    let vm = JniVm::new().expect("usagi VM init");
    let cfg = test_config(Arc::new(WindowMetrics::headless_default()));
    let handles = setup_roblox_jni(vm.vm(), &cfg).expect("setup_roblox_jni");
    handles.textbox_hide_offset.store(16, Ordering::Release);

    let env = vm.env().expect("env");
    let helper = handles.native_helper.as_object(&env).unwrap();
    let h_cls = env
        .find_class("com/roblox/client/startup/NativeHelper")
        .unwrap();
    let show = h_cls
        .method(
            "gameActivity_showKeyboard",
            "(JZ[BLcom/roblox/engine/jni/model/NativeTextBoxInfo;)V",
        )
        .unwrap();

    let mut fake_textbox = [0xAAu8; 32];
    fake_textbox[16] = 1;
    let ptr = fake_textbox.as_mut_ptr().expose_provenance() as i64;
    show.call(Some(&helper), &[Long(ptr), Boolean(true), Null, Null])
        .unwrap();

    assert_eq!(fake_textbox[16], 0);
    assert_eq!(fake_textbox[15], 0xAA);
    assert_eq!(fake_textbox[17], 0xAA);
}
