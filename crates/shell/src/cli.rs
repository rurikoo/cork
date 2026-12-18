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
            arg!(--"run-secs" <SECS> "Seconds to keep Roblox engine running (default: 5 in --headless, unlimited when windowed)")
                .required(false)
                .value_parser(value_parser!(u64)),
        )
        .arg(
            arg!(--headless "Run headless with an offscreen EGL pbuffer instead of opening a Wayland window")
                .action(ArgAction::SetTrue),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_defaults_to_windowed_without_timeout() {
        let m = build_cli().try_get_matches_from(["cork"]).unwrap();
        assert!(!m.get_flag("headless"));
        assert_eq!(m.get_one::<u64>("run-secs").copied(), None);
    }

    #[test]
    fn cli_parses_headless_and_run_secs() {
        let m = build_cli()
            .try_get_matches_from(["cork", "--headless", "--run-secs", "12"])
            .unwrap();
        assert!(m.get_flag("headless"));
        assert_eq!(m.get_one::<u64>("run-secs").copied(), Some(12));

        let m = build_cli()
            .try_get_matches_from(["cork", "--run-secs", "3"])
            .unwrap();
        assert!(!m.get_flag("headless"));
        assert_eq!(m.get_one::<u64>("run-secs").copied(), Some(3));
    }
}
