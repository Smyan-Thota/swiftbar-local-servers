//! Stopping a process together with everything it started.

use std::collections::HashMap;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::model::StartTime;
use crate::sys::{self, Signal};

const POLL_INTERVAL: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, Copy)]
pub struct Request {
    pub pid: i32,
    /// When given, the process must have started at exactly this time. This
    /// protects against the pid having been reused since it was looked up.
    pub started: Option<StartTime>,
    /// Send `SIGKILL` instead of `SIGTERM`.
    pub force: bool,
    /// How long to wait for the processes to exit.
    pub timeout: Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every signalled process has exited.
    Stopped { processes: usize },
    /// These pids were signalled but were still running at the deadline.
    StillRunning { survivors: Vec<i32> },
}

/// Signals `request.pid` and all of its descendants, then waits for them.
pub fn stop(request: Request) -> Result<Outcome> {
    if request.pid <= 1 {
        bail!("refusing to stop pid {}", request.pid);
    }
    let Some(root) = sys::process(request.pid) else {
        bail!("no running process with pid {}", request.pid);
    };
    if let Some(expected) = request.started
        && root.started != expected
    {
        bail!(
            "pid {} now belongs to a different process ({}); nothing was stopped",
            request.pid,
            root.name
        );
    }

    let targets = process_tree(request.pid, root.started)?;
    let signal = if request.force {
        Signal::Kill
    } else {
        Signal::Terminate
    };
    for &(pid, _) in &targets {
        if let Err(error) = sys::send_signal(pid, signal) {
            // A process that exited on its own in the meantime is fine, and a
            // descendant we may not signal is reported as a survivor below.
            // Only failing to signal the requested process is an error.
            let already_gone = error.raw_os_error() == Some(libc::ESRCH);
            if pid == request.pid && !already_gone {
                return Err(error).with_context(|| format!("could not signal pid {pid}"));
            }
        }
    }

    let deadline = Instant::now() + request.timeout;
    loop {
        let survivors: Vec<i32> = targets
            .iter()
            .filter(|&&(pid, started)| is_same_process(pid, started))
            .map(|&(pid, _)| pid)
            .collect();
        if survivors.is_empty() {
            return Ok(Outcome::Stopped {
                processes: targets.len(),
            });
        }
        if Instant::now() >= deadline {
            return Ok(Outcome::StillRunning { survivors });
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// The root followed by all of its descendants, each with its start time.
/// The root comes first so that a well-behaved parent gets the chance to
/// shut its own children down.
fn process_tree(root: i32, root_started: StartTime) -> Result<Vec<(i32, StartTime)>> {
    let own_pid = i32::try_from(std::process::id()).ok();

    let mut children: HashMap<i32, Vec<(i32, StartTime)>> = HashMap::new();
    let pids = sys::all_pids().context("could not list processes")?;
    for process in pids.into_iter().filter_map(sys::process) {
        children
            .entry(process.ppid)
            .or_default()
            .push((process.pid, process.started));
    }

    let mut tree = vec![(root, root_started)];
    let mut next = 0;
    while let Some(&(parent, _)) = tree.get(next) {
        next += 1;
        for &child in children.get(&parent).map_or(&[][..], Vec::as_slice) {
            // Never signal ourselves, and guard against cycles from pid reuse.
            if Some(child.0) != own_pid && !tree.iter().any(|&(pid, _)| pid == child.0) {
                tree.push(child);
            }
        }
    }
    Ok(tree)
}

fn is_same_process(pid: i32, started: StartTime) -> bool {
    sys::process(pid).is_some_and(|process| process.started == started)
}
