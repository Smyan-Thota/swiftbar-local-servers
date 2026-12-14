//! Takes a snapshot of the processes worth showing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

use crate::classify::{self, EnvFacts, Traits};
use crate::model::{Category, Entry};
use crate::procargs;
use crate::sys::{self, ArgsReader, KernelProcess};

/// Knobs that change what a scan reports.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Age beyond which a dev server or leftover is flagged as old.
    pub old_after: Duration,
}

/// Scans the process table and returns every process that is listening on a
/// TCP port or looks like orphaned dev tooling, ordered for display.
///
/// Without root this only sees the current user's processes, because the
/// kernel refuses to describe anyone else's sockets.
pub fn scan(options: Options) -> Result<Vec<Entry>> {
    let table: HashMap<i32, KernelProcess> = sys::all_pids()
        .context("could not list processes")?
        .into_iter()
        .filter_map(sys::process)
        .map(|process| (process.pid, process))
        .collect();

    let scanner = Scanner {
        options,
        table: &table,
        uid: sys::current_uid(),
        home: std::env::home_dir(),
        now: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default(),
    };
    let mut args = ArgsReader::new();
    let mut entries: Vec<Entry> = table
        .values()
        .filter_map(|process| scanner.inspect(process, &mut args))
        .collect();

    entries.sort_by(|a, b| {
        let key = |entry: &Entry| (entry.category, entry.ports().first().copied());
        key(a)
            .cmp(&key(b))
            .then(b.age.cmp(&a.age))
            .then(a.pid.cmp(&b.pid))
    });
    Ok(entries)
}

struct Scanner<'a> {
    options: Options,
    table: &'a HashMap<i32, KernelProcess>,
    uid: u32,
    home: Option<PathBuf>,
    now: Duration,
}

impl Scanner<'_> {
    /// Builds the entry for one process, or `None` if it is not of interest.
    /// Cheap checks come first: most processes are ruled out before their
    /// arguments or working directory are ever read.
    fn inspect(&self, process: &KernelProcess, args: &mut ArgsReader) -> Option<Entry> {
        let listeners = sys::listeners(process.pid, process.open_files);
        let ours = self.uid == 0 || process.uid == self.uid;
        if listeners.is_empty() && !(ours && process.ppid == 1) {
            return None;
        }

        // The file being executed, as the kernel resolves it right now.
        let running_exe = sys::exe_path(process.pid);
        let is_system = |exe: Option<&Path>| {
            exe.is_some_and(|exe| classify::is_system_path(exe, self.home.as_deref()))
        };
        if listeners.is_empty() && is_system(running_exe.as_deref()) {
            return None;
        }

        let parsed = args.read(process.pid).and_then(procargs::parse);
        let readable = parsed.is_some();
        // The path the process was launched from, recorded at exec time.
        let (argv, env, launched_exe) = parsed.map_or_else(Default::default, |parsed| {
            let argv: Vec<String> = parsed.argv.iter().map(|arg| lossy(arg)).collect();
            let env = EnvFacts::from_env(parsed.env.iter().copied());
            let launched = PathBuf::from(lossy(parsed.exec_path));
            (argv, env, launched.is_absolute().then_some(launched))
        });

        // The two paths differ more often than one would think: Chrome runs
        // from a code-signing clone outside /Applications, and a CLI is
        // commonly a symlink to a versioned file. Either may identify an app.
        let is_system = is_system(running_exe.as_deref()) || is_system(launched_exe.as_deref());
        let parent_is_app = !listeners.is_empty()
            && process.ppid > 1
            && sys::exe_path(process.ppid)
                .is_some_and(|parent| classify::is_system_path(&parent, self.home.as_deref()));

        // Once a binary is unlinked the kernel can no longer resolve it, even
        // though the process runs on. A symlinked launch path may well still
        // exist (it now points at the upgraded version), so the failed lookup
        // is the signal, not the launch path.
        let binary_deleted = match &running_exe {
            Some(exe) => matches!(exe.try_exists(), Ok(false)),
            None => readable,
        };

        let exe = running_exe.or(launched_exe);
        let exe_name = exe.as_deref().and_then(Path::file_name).map_or_else(
            || process.name.clone(),
            |name| name.to_string_lossy().into_owned(),
        );
        let invoked_name = classify::invoked_name(&argv).unwrap_or(&exe_name);
        let launchd_label = classify::launchd_job(
            process.ppid,
            env.xpc_service_name.as_deref(),
            exe.as_deref(),
        );

        let category = classify::categorize(Traits {
            listening: !listeners.is_empty(),
            ppid: process.ppid,
            is_system,
            parent_is_app,
            launchd_managed: launchd_label.is_some(),
            exe_name: &exe_name,
            invoked_name,
            argv: &argv,
        })?;
        let name = classify::display_name(invoked_name, &argv);

        let age = self
            .now
            .saturating_sub(Duration::from_secs(process.started.secs));
        let flags = classify::flags(
            category,
            &listeners,
            binary_deleted,
            launchd_label.is_some(),
            age,
            self.options.old_after,
        );

        Some(Entry {
            pid: process.pid,
            ppid: process.ppid,
            uid: process.uid,
            parent_name: self
                .table
                .get(&process.ppid)
                .map(|parent| parent.name.clone()),
            name,
            category,
            listeners,
            cwd: sys::cwd(process.pid),
            exe,
            argv,
            started: process.started,
            age,
            launcher: env.launcher,
            launchd_label,
            flags,
        })
    }
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Groups entries by category, keeping their order.
pub fn by_category(entries: &[Entry], category: Category) -> impl Iterator<Item = &Entry> {
    entries
        .iter()
        .filter(move |entry| entry.category == category)
}
