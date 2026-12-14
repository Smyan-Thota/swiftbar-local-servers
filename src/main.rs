//! `local-servers`: see what is listening on your Mac, who left it running,
//! and stop it. Works as a CLI and as a SwiftBar menu bar plugin.

#![deny(unsafe_code)]

#[cfg(not(target_os = "macos"))]
compile_error!("local-servers reads macOS kernel interfaces and only builds for macOS");

mod classify;
mod cli;
mod duration;
mod inspect;
mod install;
mod model;
mod procargs;
mod render;
mod stop;
mod sys;

use std::io::{self, IsTerminal, Write};
use std::process::{Command as Subprocess, ExitCode};

use anyhow::{Context, Result};
use clap::Parser;

use cli::{Cli, Command, InstallArgs, ListArgs, ScanArgs, StopArgs, UninstallArgs};
use stop::Outcome;

/// Exit status of `stop` when a process ignored the signal.
const EXIT_STILL_RUNNING: u8 = 2;

fn main() -> ExitCode {
    let cli = Cli::parse();
    // SwiftBar runs plugins without arguments and identifies itself through
    // the environment, so the bare binary works as a plugin too.
    let command = cli.command.unwrap_or_else(|| {
        if std::env::var_os("SWIFTBAR").is_some() {
            Command::Menu(ScanArgs::default())
        } else {
            Command::List(ListArgs::default())
        }
    });

    let result = match command {
        Command::List(args) => list(&args),
        Command::Menu(args) => menu(&args),
        Command::Stop(args) => stop(&args),
        Command::Install(args) => install(&args),
        Command::Uninstall(args) => uninstall(&args),
    };
    result.unwrap_or_else(|error| {
        eprintln!("error: {error:#}");
        ExitCode::FAILURE
    })
}

fn list(args: &ListArgs) -> Result<ExitCode> {
    let mut entries = inspect::scan(inspect::Options {
        old_after: args.scan.old_after,
    })?;
    if !args.all {
        entries.retain(|entry| entry.category != model::Category::System);
    }

    let home = std::env::home_dir();
    let output = if args.json {
        render::json::render(&entries)
    } else {
        render::table::render(
            &entries,
            &render::table::Options {
                home: home.as_deref(),
                all: args.all,
                colour: io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
            },
        )
    };
    print(&output)
}

fn menu(args: &ScanArgs) -> Result<ExitCode> {
    let entries = inspect::scan(inspect::Options {
        old_after: args.old_after,
    })?;
    let exe = std::env::current_exe().context("could not determine the path of this program")?;
    let home = std::env::home_dir();
    let output = render::swiftbar::render(
        &entries,
        &render::swiftbar::Context {
            exe: &exe,
            home: home.as_deref(),
            local_time: &sys::local_time,
        },
    );
    print(&output)
}

fn stop(args: &StopArgs) -> Result<ExitCode> {
    let result = stop::stop(stop::Request {
        pid: args.pid,
        started: args.started,
        force: args.force,
        timeout: args.timeout,
    });

    let (message, code) = match &result {
        Ok(Outcome::Stopped { processes: 1 }) => {
            (format!("Stopped pid {}.", args.pid), ExitCode::SUCCESS)
        }
        Ok(Outcome::Stopped { processes }) => {
            let children = processes - 1;
            let noun = if children == 1 {
                "process"
            } else {
                "processes"
            };
            (
                format!("Stopped pid {} and {children} child {noun}.", args.pid),
                ExitCode::SUCCESS,
            )
        }
        Ok(Outcome::StillRunning { survivors }) => (
            format!(
                "Still running after {}s: pid {}. Use Force stop.",
                args.timeout.as_secs(),
                survivors
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ExitCode::from(EXIT_STILL_RUNNING),
        ),
        Err(error) => (format!("{error:#}"), ExitCode::FAILURE),
    };
    if args.notify {
        notify(&message);
    }
    result?;
    println!("{message}");
    Ok(code)
}

fn install(args: &InstallArgs) -> Result<ExitCode> {
    let exe = std::env::current_exe().context("could not determine the path of this program")?;
    let path = install::install(&install::Plugin {
        directory: args.plugin_dir.as_deref(),
        interval: &args.interval,
        old_after: args.old_after,
        exe: &exe,
    })?;
    println!("Installed {}", path.display());
    println!("SwiftBar picks it up on its own; if it does not, choose Refresh All in SwiftBar.");
    Ok(ExitCode::SUCCESS)
}

fn uninstall(args: &UninstallArgs) -> Result<ExitCode> {
    let removed = install::uninstall(args.plugin_dir.as_deref())?;
    if removed.is_empty() {
        println!("Nothing to remove.");
    }
    for path in removed {
        println!("Removed {}", path.display());
    }
    Ok(ExitCode::SUCCESS)
}

/// Writes to stdout, treating a closed pipe (`local-servers | head`) as a
/// normal way to finish.
fn print(output: &str) -> Result<ExitCode> {
    match io::stdout().lock().write_all(output.as_bytes()) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
            Err(error).context("could not write to stdout")
        }
        _ => Ok(ExitCode::SUCCESS),
    }
}

/// Shows a desktop notification. Used when SwiftBar runs `stop` in the
/// background, where nothing printed would ever be seen. Best effort.
fn notify(message: &str) {
    let escape = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        "display notification \"{}\" with title \"Local Servers\"",
        escape(message)
    );
    let _ = Subprocess::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output();
}
