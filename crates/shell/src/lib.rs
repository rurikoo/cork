pub mod boot;
pub mod cli;

// keep optional gtk4 dependency wired for the upcoming UI
#[cfg(feature = "gui")]
use gtk4 as _;

pub const VERSION: &str = env!("BUILD_VERSION");
