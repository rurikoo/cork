use jni_sys::{JNIEnv, jboolean, jint, jlong, jobject};

use super::cast_fn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivityPhase {
    Initialized,
    Started,
    Resumed,
    Terminated,
}

#[derive(Clone, Copy)]
pub(super) enum SurfaceDestroyedFn {
    WithSurface(unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jobject)),
    HandleOnly(unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)),
}

#[derive(Clone, Copy)]
pub(super) enum ConfigurationChangedFn {
    WithConfig(unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jobject)),
    HandleOnly(unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)),
}

#[derive(Clone, Copy, Default)]
pub(super) struct GameActivityFns {
    pub(super) on_start: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)>,
    pub(super) on_resume: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)>,
    pub(super) on_window_focus_changed:
        Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jboolean)>,
    pub(super) on_surface_created:
        Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jobject)>,
    pub(super) on_surface_changed:
        Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong, jobject, jint, jint, jint)>,
    pub(super) on_configuration_changed: Option<ConfigurationChangedFn>,
    pub(super) on_surface_destroyed: Option<SurfaceDestroyedFn>,
    pub(super) on_pause: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)>,
    pub(super) on_stop: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)>,
    pub(super) terminate: Option<unsafe extern "C" fn(*mut JNIEnv, jobject, jlong)>,
}

impl GameActivityFns {
    pub(super) fn resolve(game_act_cls: &jni::usagi::Class<'_>) -> Self {
        let lookup = |name: &str, sig: &str| game_act_cls.native_method_ptr(name, sig).ok();

        let on_configuration_changed = lookup(
            "onConfigurationChangedNative",
            "(JLandroid/content/res/Configuration;)V",
        )
        .map(|p| ConfigurationChangedFn::WithConfig(unsafe { cast_fn(p.as_ptr()) }))
        .or_else(|| {
            lookup("onConfigurationChangedNative", "(J)V")
                .map(|p| ConfigurationChangedFn::HandleOnly(unsafe { cast_fn(p.as_ptr()) }))
        });

        let on_surface_destroyed = lookup("onSurfaceDestroyedNative", "(JLandroid/view/Surface;)V")
            .map(|p| SurfaceDestroyedFn::WithSurface(unsafe { cast_fn(p.as_ptr()) }))
            .or_else(|| {
                lookup("onSurfaceDestroyedNative", "(J)V")
                    .map(|p| SurfaceDestroyedFn::HandleOnly(unsafe { cast_fn(p.as_ptr()) }))
            });

        Self {
            on_start: lookup("onStartNative", "(J)V").map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_resume: lookup("onResumeNative", "(J)V").map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_window_focus_changed: lookup("onWindowFocusChangedNative", "(JZ)V")
                .map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_surface_created: lookup("onSurfaceCreatedNative", "(JLandroid/view/Surface;)V")
                .map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_surface_changed: lookup("onSurfaceChangedNative", "(JLandroid/view/Surface;III)V")
                .map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_configuration_changed,
            on_surface_destroyed,
            on_pause: lookup("onPauseNative", "(J)V").map(|p| unsafe { cast_fn(p.as_ptr()) }),
            on_stop: lookup("onStopNative", "(J)V").map(|p| unsafe { cast_fn(p.as_ptr()) }),
            terminate: lookup("terminateNativeCode", "(J)V")
                .map(|p| unsafe { cast_fn(p.as_ptr()) }),
        }
    }
}

pub(super) struct GameActivityLifecycle {
    raw_env: *mut JNIEnv,
    activity: jobject,
    surface: jobject,
    configuration: jobject,
    handle: jlong,
    fns: GameActivityFns,
    phase: ActivityPhase,
    focused: bool,
    surface_created: bool,
}

impl GameActivityLifecycle {
    pub(super) fn new(
        raw_env: *mut JNIEnv,
        activity: jobject,
        surface: jobject,
        configuration: jobject,
        handle: jlong,
        fns: GameActivityFns,
    ) -> Self {
        Self {
            raw_env,
            activity,
            surface,
            configuration,
            handle,
            fns,
            phase: ActivityPhase::Initialized,
            focused: false,
            surface_created: false,
        }
    }

    pub(super) fn start_and_present(&mut self, width: i32, height: i32, debug: bool) {
        if self.phase == ActivityPhase::Terminated {
            return;
        }
        if self.phase == ActivityPhase::Initialized {
            if debug {
                println!("[boot] 6/9 GameActivity.onStartNative + onResumeNative");
            }
            if let Some(on_start) = self.fns.on_start {
                unsafe { on_start(self.raw_env, self.activity, self.handle) };
            }
            self.phase = ActivityPhase::Started;
        }
        if self.phase == ActivityPhase::Started {
            if let Some(on_resume) = self.fns.on_resume {
                unsafe { on_resume(self.raw_env, self.activity, self.handle) };
            }
            self.phase = ActivityPhase::Resumed;
        }
        // grant initial focus so the engine renders a first frame and maps the surface
        self.on_focus_changed(true);
        if !self.surface_created {
            if debug {
                println!("[boot] 7/9 GameActivity.onSurfaceCreatedNative + onSurfaceChangedNative");
            }
            if let Some(on_surf) = self.fns.on_surface_created {
                unsafe { on_surf(self.raw_env, self.activity, self.handle, self.surface) };
            }
            self.surface_created = true;
        }
        if let Some(on_changed) = self.fns.on_surface_changed {
            unsafe {
                on_changed(
                    self.raw_env,
                    self.activity,
                    self.handle,
                    self.surface,
                    1,
                    width,
                    height,
                );
            }
        }
    }

    pub(super) fn on_resize(&mut self, width: i32, height: i32) {
        if self.phase == ActivityPhase::Terminated {
            return;
        }
        if let Some(on_cfg) = self.fns.on_configuration_changed {
            match on_cfg {
                ConfigurationChangedFn::WithConfig(f) => unsafe {
                    f(self.raw_env, self.activity, self.handle, self.configuration);
                },
                ConfigurationChangedFn::HandleOnly(f) => unsafe {
                    f(self.raw_env, self.activity, self.handle);
                },
            }
        }
        if self.surface_created
            && let Some(on_changed) = self.fns.on_surface_changed
        {
            unsafe {
                on_changed(
                    self.raw_env,
                    self.activity,
                    self.handle,
                    self.surface,
                    1,
                    width,
                    height,
                );
            }
        }
    }

    pub(super) fn on_focus_changed(&mut self, focused: bool) {
        if self.phase == ActivityPhase::Terminated || self.focused == focused {
            return;
        }
        self.focused = focused;
        if let Some(on_focus) = self.fns.on_window_focus_changed {
            unsafe { on_focus(self.raw_env, self.activity, self.handle, focused) };
        }
    }

    pub(super) fn shutdown(&mut self, debug: bool) {
        if self.phase == ActivityPhase::Terminated {
            return;
        }
        if debug {
            println!("[boot] shutting down GameActivity lifecycle");
        }
        self.on_focus_changed(false);
        if self.surface_created {
            self.surface_created = false;
            if let Some(on_destroyed) = self.fns.on_surface_destroyed {
                match on_destroyed {
                    SurfaceDestroyedFn::WithSurface(f) => unsafe {
                        f(self.raw_env, self.activity, self.handle, self.surface);
                    },
                    SurfaceDestroyedFn::HandleOnly(f) => unsafe {
                        f(self.raw_env, self.activity, self.handle);
                    },
                }
            }
        }
        if self.phase == ActivityPhase::Resumed {
            if let Some(on_pause) = self.fns.on_pause {
                unsafe { on_pause(self.raw_env, self.activity, self.handle) };
            }
            self.phase = ActivityPhase::Started;
        }
        if self.phase == ActivityPhase::Started {
            if let Some(on_stop) = self.fns.on_stop {
                unsafe { on_stop(self.raw_env, self.activity, self.handle) };
            }
            self.phase = ActivityPhase::Initialized;
        }
        if let Some(terminate) = self.fns.terminate {
            unsafe { terminate(self.raw_env, self.activity, self.handle) };
        }
        self.phase = ActivityPhase::Terminated;
    }
}

impl Drop for GameActivityLifecycle {
    fn drop(&mut self) {
        self.shutdown(false);
    }
}
