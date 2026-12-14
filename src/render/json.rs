//! Machine-readable output for scripts.

use std::path::Path;

use serde::Serialize;

use crate::model::{Category, Entry, Flag};

#[derive(Serialize)]
struct Report<'a> {
    processes: Vec<Process<'a>>,
}

#[derive(Serialize)]
struct Process<'a> {
    pid: i32,
    ppid: i32,
    uid: u32,
    parent: Option<&'a str>,
    name: &'a str,
    category: Category,
    listeners: Vec<Socket>,
    cwd: Option<&'a Path>,
    exe: Option<&'a Path>,
    command: &'a [String],
    /// Seconds since the Unix epoch.
    started_at: u64,
    /// Pass to `stop --started` to make sure the pid still means this process.
    start_token: String,
    age_seconds: u64,
    launcher: Option<&'a str>,
    launchd_label: Option<&'a str>,
    flags: &'a [Flag],
}

#[derive(Serialize)]
struct Socket {
    address: String,
    port: u16,
    exposed: bool,
}

pub fn render(entries: &[Entry]) -> String {
    let report = Report {
        processes: entries.iter().map(process).collect(),
    };
    let mut out = serde_json::to_string_pretty(&report)
        .expect("a report of strings and numbers always serializes");
    out.push('\n');
    out
}

fn process(entry: &Entry) -> Process<'_> {
    Process {
        pid: entry.pid,
        ppid: entry.ppid,
        uid: entry.uid,
        parent: entry.parent_name.as_deref(),
        name: &entry.name,
        category: entry.category,
        listeners: entry
            .listeners
            .iter()
            .map(|listener| Socket {
                address: listener.addr.to_string(),
                port: listener.port,
                exposed: listener.is_exposed(),
            })
            .collect(),
        cwd: entry.cwd.as_deref(),
        exe: entry.exe.as_deref(),
        command: &entry.argv,
        started_at: entry.started.secs,
        start_token: entry.started.to_string(),
        age_seconds: entry.age.as_secs(),
        launcher: entry.launcher.as_deref(),
        launchd_label: entry.launchd_label.as_deref(),
        flags: &entry.flags,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::fixtures::sample;

    #[test]
    fn exposes_a_stable_schema() {
        let value: serde_json::Value = serde_json::from_str(&render(&[sample()])).unwrap();
        let process = &value["processes"][0];

        assert_eq!(process["pid"], 4242);
        assert_eq!(process["name"], "vite");
        assert_eq!(process["category"], "dev-server");
        assert_eq!(process["parent"], "zsh");
        assert_eq!(process["cwd"], "/Users/me/code/shop");
        assert_eq!(process["start_token"], "1765400556.000123");
        assert_eq!(process["started_at"], 1_765_400_556_u64);
        assert_eq!(process["age_seconds"], 90_000);
        assert_eq!(process["launcher"], "Grok");
        assert_eq!(process["launchd_label"], serde_json::Value::Null);
        assert_eq!(
            process["flags"],
            serde_json::json!(["open-to-network", "old"])
        );
        assert_eq!(
            process["listeners"],
            serde_json::json!([{ "address": "0.0.0.0", "port": 3005, "exposed": true }])
        );
        assert_eq!(process["command"][0], "node");
    }

    #[test]
    fn renders_an_empty_report() {
        let value: serde_json::Value = serde_json::from_str(&render(&[])).unwrap();
        assert_eq!(value, serde_json::json!({ "processes": [] }));
    }
}
