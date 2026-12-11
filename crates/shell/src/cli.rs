use clap::{ArgAction, Command, arg, command, value_parser};
use std::path::PathBuf;

#[must_use]
pub fn build_cli() -> Command {
    command!()
        .version(crate::VERSION)
        .subcommand(Command::new("info").about("Print information"))
        .arg(arg!(-d --debug "Enable debug logging").action(ArgAction::SetTrue))
        .arg(
            arg!(-a --apk <PATH> "Use custom APK file")
                .required(false)
                .value_parser(value_parser!(PathBuf)),
        )
        .arg(
            arg!(--abi <ABI> "Override target Android ABI (default: host arch)")
                .required(false)
                .value_parser(value_parser!(String)),
        )
        .arg(
            arg!(--"data-dir" <PATH> "Override cork data/extraction directory")
                .required(false)
                .value_parser(value_parser!(PathBuf)),
        )
        .arg(
            arg!(--"dump-jni" <PATH> "Write usagi/libjnivm class dump after startup")
                .required(false)
                .value_parser(value_parser!(PathBuf)),
        )
        .arg(
            arg!(--"run-secs" <SECS> "Seconds to keep Roblox engine running in headless mode")
                .required(false)
                .default_value("5")
                .value_parser(value_parser!(u64)),
        )
        .arg(arg!(--headless "Run without GTK4 shell window (default)").action(ArgAction::SetTrue))
        .arg(
            arg!(--gui "Launch placeholder GTK4 shell window after boot")
                .action(ArgAction::SetTrue)
                .conflicts_with("headless"),
        )
}
