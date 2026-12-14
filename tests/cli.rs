//! End-to-end tests: the real binary, run against real processes.
//!
//! Several tests need another process that listens on a port. Rather than
//! depend on whatever happens to be installed, they start a second copy of
//! this test binary running only [`helper_listen`].

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_local-servers");
const HELPER_ENV: &str = "LOCAL_SERVERS_TEST_HELPER";
const PATIENCE: Duration = Duration::from_secs(10);

fn local_servers(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env_remove("SWIFTBAR")
        .output()
        .expect("the binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Every process the tool reports, as JSON.
fn report() -> Vec<Value> {
    let output = local_servers(&["list", "--json", "--all"]);
    assert!(output.status.success(), "list failed: {}", stderr(&output));
    let report: Value = serde_json::from_str(&stdout(&output)).expect("valid JSON");
    report["processes"]
        .as_array()
        .expect("a process list")
        .clone()
}

fn find(pid: u32) -> Option<Value> {
    report().into_iter().find(|process| process["pid"] == pid)
}

/// Polls until `probe` returns something, failing the test at the deadline.
fn eventually<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(25));
    }
}

fn is_running(pid: u32) -> bool {
    Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The body of the helper process, not a test in its own right: listens on
/// a loopback port, announces it, and waits to be stopped.
#[test]
#[ignore = "helper process started by the other tests"]
fn helper_listen() {
    if std::env::var_os(HELPER_ENV).is_none() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    println!("PORT={}", listener.local_addr().unwrap().port());
    thread::sleep(Duration::from_secs(600));
}

/// A child process listening on `port`. Killed when dropped.
struct Helper {
    child: Child,
    port: u16,
}

impl Helper {
    /// Starts the helper from this test binary.
    fn spawn() -> Self {
        Self::spawn_from(&std::env::current_exe().unwrap())
    }

    fn spawn_from(exe: &Path) -> Self {
        let mut child = Command::new(exe)
            .args(["--exact", "helper_listen", "--ignored", "--nocapture"])
            .env(HELPER_ENV, "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the helper starts");
        let port = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .find_map(|line| line.strip_prefix("PORT=")?.parse().ok())
            .expect("the helper announces its port");
        Self { child, port }
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// This helper's entry in the report, once it shows up.
    fn entry(&self) -> Value {
        eventually("the helper to be listed", || find(self.pid()))
    }

    fn start_token(&self) -> String {
        self.entry()["start_token"].as_str().unwrap().to_owned()
    }

    fn has_exited(&mut self) -> bool {
        self.child.try_wait().unwrap().is_some()
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A shell running `script`, which must print one line once it is ready.
struct Shell {
    child: Child,
    first_line: String,
}

impl Shell {
    fn spawn(script: &str) -> Self {
        let mut child = Command::new("/bin/sh")
            .args(["-c", script])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut first_line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut first_line)
            .unwrap();
        Self {
            child,
            first_line: first_line.trim().to_owned(),
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn reports_a_listener_in_another_process() {
    let helper = Helper::spawn();
    let entry = helper.entry();

    assert_eq!(entry["category"], "tool");
    assert_eq!(entry["ppid"], std::process::id());
    assert_eq!(
        entry["listeners"],
        serde_json::json!([{ "address": "127.0.0.1", "port": helper.port, "exposed": false }])
    );
    assert_eq!(entry["flags"], serde_json::json!([]));
    assert_eq!(entry["command"][1], "--exact");
    assert!(entry["age_seconds"].as_u64().unwrap() < 60);
    assert_eq!(
        Path::new(entry["exe"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        std::env::current_exe().unwrap().canonicalize().unwrap()
    );
}

#[test]
fn recognises_what_started_a_process_without_leaking_its_environment() {
    let exe = std::env::current_exe().unwrap();
    let mut child = Command::new(&exe)
        .args(["--exact", "helper_listen", "--ignored", "--nocapture"])
        .env(HELPER_ENV, "1")
        .env("CLAUDECODE", "1")
        .env("SUPER_SECRET_TOKEN", "hunter2-do-not-print")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let entry = eventually("the helper to be listed", || find(pid));
    let menu = stdout(&local_servers(&["menu"]));
    let table = stdout(&local_servers(&["list", "--all"]));
    child.kill().unwrap();
    child.wait().unwrap();

    assert_eq!(entry["launcher"], "Claude Code");
    for output in [entry.to_string(), menu, table] {
        assert!(!output.contains("hunter2"), "environment value leaked");
        assert!(
            !output.contains("SUPER_SECRET_TOKEN"),
            "environment name leaked"
        );
    }
}

#[test]
fn stops_a_process_identified_by_pid_and_start_time() {
    let mut helper = Helper::spawn();
    let pid = helper.pid().to_string();
    let token = helper.start_token();

    let output = local_servers(&["stop", &pid, "--started", &token]);

    assert!(output.status.success(), "stop failed: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("Stopped pid {pid}.\n"));
    assert!(helper.has_exited());
    assert!(find(helper.pid()).is_none());
}

#[test]
fn refuses_to_stop_when_the_pid_belongs_to_a_different_process() {
    let mut helper = Helper::spawn();
    let pid = helper.pid().to_string();
    helper.entry();

    let output = local_servers(&["stop", &pid, "--started", "1000000000.000000"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("now belongs to a different process"));
    assert!(stderr(&output).contains("nothing was stopped"));
    assert!(!helper.has_exited());
}

#[test]
fn reports_a_pid_that_does_not_exist() {
    let output = local_servers(&["stop", "2147483647"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("no running process with pid 2147483647"));
}

#[test]
fn stops_child_processes_too() {
    let shell = Shell::spawn("sleep 300 & echo $!; wait");
    let grandchild: u32 = shell.first_line.parse().unwrap();
    assert!(is_running(grandchild));

    let output = local_servers(&["stop", &shell.child.id().to_string()]);

    assert!(output.status.success(), "stop failed: {}", stderr(&output));
    assert_eq!(
        stdout(&output),
        format!("Stopped pid {} and 1 child process.\n", shell.child.id())
    );
    assert!(!is_running(grandchild));
}

#[test]
fn says_when_a_process_ignores_the_signal_and_can_force_it() {
    let mut shell = Shell::spawn("trap '' TERM; echo ready; while :; do sleep 1; done");
    assert_eq!(shell.first_line, "ready");
    let pid = shell.child.id().to_string();

    let polite = local_servers(&["stop", &pid, "--timeout", "1s"]);
    assert_eq!(polite.status.code(), Some(2));
    assert!(stdout(&polite).starts_with("Still running after 1s: pid "));
    assert!(shell.child.try_wait().unwrap().is_none());

    let forced = local_servers(&["stop", &pid, "--force"]);
    assert!(forced.status.success(), "stop failed: {}", stderr(&forced));
    assert!(shell.child.try_wait().unwrap().is_some());
}

#[test]
fn flags_a_process_whose_binary_was_deleted() {
    let directory = tempfile::tempdir().unwrap();
    let copy = directory.path().join("napper");
    fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();

    let helper = Helper::spawn_from(&copy);
    assert_eq!(helper.entry()["flags"], serde_json::json!([]));

    fs::remove_file(&copy).unwrap();
    let flags = eventually("the deleted binary to be flagged", || {
        let flags = find(helper.pid())?["flags"].clone();
        (flags != serde_json::json!([])).then_some(flags)
    });
    assert_eq!(flags, serde_json::json!(["binary-deleted"]));
}

#[test]
fn the_menu_is_well_formed_and_its_stop_action_works() {
    let mut helper = Helper::spawn();
    let token = helper.start_token();

    let output = local_servers(&["menu"]);
    assert!(output.status.success(), "menu failed: {}", stderr(&output));
    let menu = stdout(&output);

    let mut lines = menu.lines();
    let header = lines.next().unwrap();
    let (count, params) = header.split_once(" | ").expect("a header with parameters");
    assert!(count.parse::<u32>().is_ok(), "header was `{header}`");
    assert!(params.starts_with("sfimage="));
    assert_eq!(lines.next(), Some("---"));
    for expected in [
        "DEV SERVERS (",
        "LEFTOVERS WITH NO PORT (",
        "AGENTS AND TOOLS (",
        "Apps and system (",
    ] {
        assert!(menu.contains(expected), "missing `{expected}`");
    }
    assert!(menu.ends_with("Refresh | refresh=true\n"));

    // Run the Stop item exactly as written, the way SwiftBar would.
    let stop = menu
        .lines()
        .find(|line| {
            line.starts_with("--Stop | ") && line.contains(&format!("param2={} ", helper.pid()))
        })
        .expect("a Stop item for the helper");
    let (_, params) = stop.split_once(" | ").unwrap();
    let program = params
        .strip_prefix("bash=\"")
        .and_then(|rest| rest.split_once('"'))
        .map(|(program, _)| program)
        .expect("a quoted program path");
    let mut arguments: Vec<(u32, &str)> = params
        .split(' ')
        .filter_map(|param| param.strip_prefix("param")?.split_once('='))
        .map(|(index, value)| (index.parse().unwrap(), value))
        .collect();
    arguments.sort_unstable();
    let arguments: Vec<&str> = arguments
        .into_iter()
        .map(|(_, value)| value)
        .filter(|value| *value != "--notify")
        .collect();
    assert_eq!(
        Path::new(program).canonicalize().unwrap(),
        Path::new(BIN).canonicalize().unwrap()
    );
    assert_eq!(
        arguments,
        ["stop", &helper.pid().to_string(), "--started", &token]
    );

    assert!(
        Command::new(program)
            .args(&arguments)
            .status()
            .unwrap()
            .success()
    );
    assert!(helper.has_exited());
}

#[test]
fn prints_the_menu_when_swiftbar_runs_it_bare() {
    let inside_swiftbar = Command::new(BIN).env("SWIFTBAR", "1").output().unwrap();
    assert_eq!(stdout(&inside_swiftbar).lines().nth(1), Some("---"));

    let in_a_terminal = local_servers(&[]);
    assert!(in_a_terminal.status.success());
    assert!(!stdout(&in_a_terminal).contains("sfimage="));
}

#[test]
fn the_table_hides_apps_unless_asked() {
    let helper = Helper::spawn();
    helper.entry();

    let table = stdout(&local_servers(&["list"]));
    assert!(table.contains("AGENTS AND TOOLS\n"));
    assert!(table.contains(&format!(":{}", helper.port)));
    assert!(!table.contains("APPS AND SYSTEM"));
    assert!(!table.contains('\x1b'), "colour codes in piped output");
}

#[test]
fn installs_a_working_plugin_and_removes_it_again() {
    let directory = tempfile::tempdir().unwrap();
    let plugin_dir = directory.path().to_str().unwrap();

    let installed = local_servers(&["install", "--plugin-dir", plugin_dir, "--interval", "10s"]);
    assert!(
        installed.status.success(),
        "install failed: {}",
        stderr(&installed)
    );
    let plugin = directory.path().join("local-servers.10s.sh");
    assert!(stdout(&installed).contains(&plugin.display().to_string()));
    assert_eq!(
        fs::metadata(&plugin).unwrap().permissions().mode() & 0o111,
        0o111
    );

    // The plugin is what SwiftBar executes, so run it.
    let menu = Command::new(&plugin).output().unwrap();
    assert!(menu.status.success());
    assert_eq!(stdout(&menu).lines().nth(1), Some("---"));

    let removed = local_servers(&["uninstall", "--plugin-dir", plugin_dir]);
    assert!(removed.status.success());
    assert!(!plugin.exists());
    assert_eq!(
        stdout(&local_servers(&["uninstall", "--plugin-dir", plugin_dir])),
        "Nothing to remove.\n"
    );
}

#[test]
fn rejects_dangerous_or_malformed_arguments() {
    for args in [
        &["stop", "1"][..],
        &["stop", "0"],
        &["stop", "abc"],
        &["stop", "42", "--started", "yesterday"],
        &["list", "--old-after", "soon"],
        &["frobnicate"],
    ] {
        let output = local_servers(args);
        assert_eq!(output.status.code(), Some(2), "accepted {args:?}");
        assert!(stdout(&output).is_empty());
    }

    let directory = tempfile::tempdir().unwrap();
    let plugin_dir = directory.path().to_str().unwrap();
    let output = local_servers(&["install", "--plugin-dir", plugin_dir, "--interval", "often"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("invalid refresh interval"));
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

/// The independent check: `lsof` reads the same kernel tables through its
/// own code, so the two must agree on every listening socket.
#[test]
#[ignore = "compares against lsof on the live system; run with `cargo test -- --ignored`"]
fn agrees_with_lsof_about_every_listener() {
    fn ours() -> BTreeSet<(u64, String)> {
        let mut found = BTreeSet::new();
        for process in report() {
            for listener in process["listeners"].as_array().unwrap() {
                let address = listener["address"].as_str().unwrap();
                let host = match address {
                    "0.0.0.0" | "::" => "*".to_owned(),
                    v6 if v6.contains(':') => format!("[{v6}]"),
                    v4 => v4.to_owned(),
                };
                found.insert((
                    process["pid"].as_u64().unwrap(),
                    format!("{host}:{}", listener["port"]),
                ));
            }
        }
        found
    }

    fn theirs() -> BTreeSet<(u64, String)> {
        let output = Command::new("/usr/sbin/lsof")
            .args(["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpn"])
            .output()
            .expect("lsof runs");
        let mut found = BTreeSet::new();
        let mut pid = 0;
        for line in stdout(&output).lines() {
            match line.split_at(1) {
                ("p", value) => pid = value.parse().unwrap(),
                ("n", value) => {
                    found.insert((pid, value.to_owned()));
                }
                _ => {}
            }
        }
        found
    }

    // Processes come and go between the two snapshots, so allow a few tries.
    let (mut left, mut right) = (ours(), theirs());
    for _ in 0..5 {
        if left == right {
            break;
        }
        thread::sleep(Duration::from_millis(200));
        (left, right) = (ours(), theirs());
    }
    assert!(!right.is_empty(), "lsof found no listeners at all");
    assert_eq!(left, right, "left: local-servers, right: lsof");
}
