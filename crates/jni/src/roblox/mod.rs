mod android;
mod engine;
mod input;
mod params;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use usagi::{Error, GlobalRef, Vm};

use crate::metrics::WindowMetrics;

/// commands emitted by roblox native textbox callbacks
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextBoxCommand {
    Show {
        textbox_ptr: i64,
        use_overlay: bool,
        initial_text: String,
        selection_utf16: Option<(usize, usize)>,
        multiline: bool,
        manual_focus_release: bool,
        editable: bool,
    },
    Hide,
    LuaTextChanged {
        text: String,
        selection_utf16: Option<(usize, usize)>,
    },
}

/// configuration for the roblox jni environment
#[derive(Debug, Clone)]
pub struct RobloxConfig {
    pub files_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub external_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub base_url: String,
    pub roblox_version: String,
    pub package_name: String,
    pub abi: String,
    pub metrics: Arc<WindowMetrics>,
}

/// global jni handles for fake host objects
pub struct RobloxHandles {
    pub application: GlobalRef,
    pub activity: GlobalRef,
    pub input_connection: GlobalRef,
    pub asset_manager: GlobalRef,
    pub configuration: GlobalRef,
    pub surface: GlobalRef,
    pub native_helper: GlobalRef,
    pub local_storage_manager: GlobalRef,
    pub device_params: GlobalRef,
    pub device_static_params: GlobalRef,
    pub platform_params: GlobalRef,
    pub init_params: GlobalRef,
    pub bootstrap_requested: Arc<Mutex<bool>>,
    pub textbox_commands: Arc<Mutex<VecDeque<TextBoxCommand>>>,
    pub textbox_hide_offset: Arc<AtomicUsize>,
}

/// register baseline roblox jni classes and allocate host objects
pub fn setup_roblox_jni(vm: &Vm, cfg: &RobloxConfig) -> Result<RobloxHandles, Error> {
    let env = vm.env()?;
    let bootstrap_requested = Arc::new(Mutex::new(false));
    let textbox_commands = Arc::new(Mutex::new(VecDeque::new()));
    let textbox_hide_offset = Arc::new(AtomicUsize::new(0));

    let android = android::register(&env, cfg)?;
    let params = params::register(&env, cfg)?;
    input::register_types(&env)?;
    let engine = engine::register(
        &env,
        &android,
        &params,
        Arc::clone(&bootstrap_requested),
        &textbox_commands,
        &textbox_hide_offset,
    )?;

    Ok(RobloxHandles {
        application: engine.application,
        activity: engine.activity,
        input_connection: engine.input_connection,
        asset_manager: android.asset_manager,
        configuration: android.configuration,
        surface: android.surface,
        native_helper: engine.native_helper,
        local_storage_manager: engine.local_storage_manager,
        device_params: params.device,
        device_static_params: params.device_static,
        platform_params: params.platform,
        init_params: params.init,
        bootstrap_requested,
        textbox_commands,
        textbox_hide_offset,
    })
}
