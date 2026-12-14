//! Command line definition.

use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};

use crate::duration;
use crate::model::StartTime;

/// See what is listening on your Mac, who left it running, and stop it.
///
/// Run with no command to list everything. Inside SwiftBar the same binary
/// prints the menu instead.
#[derive(Debug, Parser)]
#[command(version, max_term_width = 100)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List dev servers, leftover processes and other listeners
    List(ListArgs),
    /// Print the SwiftBar menu
    Menu(ScanArgs),
    /// Stop a process and everything it started
    Stop(StopArgs),
    /// Install the SwiftBar plugin
    Install(InstallArgs),
    /// Remove the SwiftBar plugin
    Uninstall(UninstallArgs),
}

#[derive(Debug, Args)]
pub struct ScanArgs {
    /// Flag dev servers and leftovers that have been running longer than this
    #[arg(long, value_name = "DURATION", default_value = "24h", value_parser = duration::parse)]
    pub old_after: Duration,
}

impl Default for ScanArgs {
    fn default() -> Self {
        Self {
            old_after: Duration::from_secs(24 * 3_600),
        }
    }
}

#[derive(Debug, Args, Default)]
pub struct ListArgs {
    /// Print JSON instead of a table
    #[arg(long)]
    pub json: bool,

    /// Include listeners that belong to macOS and installed apps
    #[arg(long, short)]
    pub all: bool,

    #[command(flatten)]
    pub scan: ScanArgs,
}

#[derive(Debug, Args)]
pub struct StopArgs {
    /// The process to stop; its child processes are stopped too
    #[arg(value_parser = clap::value_parser!(i32).range(2..))]
    pub pid: i32,

    /// Only stop the process if it started at this time
    ///
    /// Guards against the pid having been reused by another process. Take
    /// the value from `start_token` in `list --json`.
    #[arg(long, value_name = "TOKEN")]
    pub started: Option<StartTime>,

    /// Send SIGKILL instead of SIGTERM
    #[arg(long, short)]
    pub force: bool,

    /// How long to wait for the processes to exit
    #[arg(long, value_name = "DURATION", default_value = "5s", value_parser = duration::parse)]
    pub timeout: Duration,

    /// Also report the result as a desktop notification
    #[arg(long)]
    pub notify: bool,
}

#[derive(Debug, Args)]
pub struct InstallArgs {
    /// SwiftBar's plugin folder [default: read from SwiftBar's preferences]
    #[arg(long, value_name = "DIR")]
    pub plugin_dir: Option<PathBuf>,

    /// How often SwiftBar refreshes the menu, e.g. 10s, 30s, 1m
    #[arg(long, value_name = "INTERVAL", default_value = "30s")]
    pub interval: String,

    /// Flag dev servers and leftovers that have been running longer than this
    #[arg(long, value_name = "DURATION", value_parser = duration::parse)]
    pub old_after: Option<Duration>,
}

#[derive(Debug, Args)]
pub struct UninstallArgs {
    /// SwiftBar's plugin folder [default: read from SwiftBar's preferences]
    #[arg(long, value_name = "DIR")]
    pub plugin_dir: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn definition_is_internally_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_stop_with_all_options() {
        let cli = Cli::try_parse_from([
            "local-servers",
            "stop",
            "4242",
            "--started",
            "1765400556.000123",
            "--force",
            "--timeout",
            "2s",
            "--notify",
        ])
        .unwrap();
        let Some(Command::Stop(args)) = cli.command else {
            panic!("expected the stop command");
        };
        assert_eq!(args.pid, 4242);
        assert_eq!(args.started.unwrap().to_string(), "1765400556.000123");
        assert!(args.force && args.notify);
        assert_eq!(args.timeout, Duration::from_secs(2));
    }

    #[test]
    fn refuses_to_stop_launchd_or_a_process_group() {
        for pid in ["1", "0", "-1", "-4242"] {
            assert!(
                Cli::try_parse_from(["local-servers", "stop", "--", pid]).is_err(),
                "accepted pid {pid}"
            );
        }
    }

    #[test]
    fn rejects_bad_durations_and_tokens() {
        assert!(Cli::try_parse_from(["local-servers", "list", "--old-after", "soon"]).is_err());
        assert!(Cli::try_parse_from(["local-servers", "stop", "42", "--started", "nope"]).is_err());
    }
}
