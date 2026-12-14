//! Installing and removing the SwiftBar plugin.
//!
//! The plugin is a three-line shell script that execs this binary. SwiftBar
//! reads the refresh interval from its file name and its settings from the
//! comment block, neither of which a bare binary could carry.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::duration::format_exact;

const PLUGIN_NAME: &str = "local-servers";
const SWIFTBAR_DOMAIN: &str = "com.ameba.SwiftBar";
/// Marks a wrapper as ours, so it is safe to replace or remove.
const MARKER: &str = "# Managed by `local-servers install`; changes will be overwritten.";

pub struct Plugin<'a> {
    /// The plugin folder; looked up from SwiftBar's preferences when `None`.
    pub directory: Option<&'a Path>,
    /// Refresh interval in SwiftBar's notation, e.g. `30s`.
    pub interval: &'a str,
    /// Passed through to `menu --old-after` when set.
    pub old_after: Option<Duration>,
    /// The binary the plugin should run.
    pub exe: &'a Path,
}

/// Writes the plugin script and returns its path. Any script from an earlier
/// install is replaced, including one with a different refresh interval.
pub fn install(plugin: &Plugin<'_>) -> Result<PathBuf> {
    validate_interval(plugin.interval)?;
    let directory = resolve_directory(plugin.directory)?;
    fs::create_dir_all(&directory)
        .with_context(|| format!("could not create {}", directory.display()))?;

    let target = directory.join(format!("{PLUGIN_NAME}.{}.sh", plugin.interval));
    if target.exists() && !is_managed(&target) {
        bail!(
            "{} already exists and was not created by this tool; move it away first",
            target.display()
        );
    }
    remove_managed(&directory)?;

    fs::write(&target, script(plugin.exe, plugin.old_after))
        .with_context(|| format!("could not write {}", target.display()))?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755))
        .with_context(|| format!("could not make {} executable", target.display()))?;
    Ok(target)
}

/// Removes every plugin script this tool installed and returns their paths.
pub fn uninstall(directory: Option<&Path>) -> Result<Vec<PathBuf>> {
    remove_managed(&resolve_directory(directory)?)
}

fn resolve_directory(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(directory) = explicit {
        return Ok(directory.to_owned());
    }
    let output = Command::new("/usr/bin/defaults")
        .args(["read", SWIFTBAR_DOMAIN, "PluginDirectory"])
        .output()
        .context("could not run `defaults` to find SwiftBar's plugin folder")?;
    let directory = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || directory.is_empty() {
        bail!(
            "SwiftBar has no plugin folder yet. Open SwiftBar once to choose one, \
             or pass --plugin-dir"
        );
    }
    Ok(PathBuf::from(directory))
}

fn remove_managed(directory: &Path) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    let Ok(listing) = fs::read_dir(directory) else {
        return Ok(removed);
    };
    for path in listing.filter_map(|entry| Some(entry.ok()?.path())) {
        if is_plugin_file_name(&path) && is_managed(&path) {
            fs::remove_file(&path)
                .with_context(|| format!("could not remove {}", path.display()))?;
            removed.push(path);
        }
    }
    removed.sort();
    Ok(removed)
}

fn is_plugin_file_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(PLUGIN_NAME)?.strip_suffix(".sh"))
        .is_some_and(|middle| middle.starts_with('.'))
}

fn is_managed(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|content| content.contains(MARKER))
}

/// SwiftBar accepts a number followed by `ms`, `s`, `m`, `h` or `d`.
fn validate_interval(interval: &str) -> Result<()> {
    let digits = interval.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit = &interval[digits.len()..];
    let valid = !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && digits.parse::<u64>().is_ok_and(|amount| amount > 0)
        && matches!(unit, "ms" | "s" | "m" | "h" | "d");
    if !valid {
        bail!("invalid refresh interval `{interval}` (try 10s, 30s, 1m or 5m)");
    }
    Ok(())
}

fn script(exe: &Path, old_after: Option<Duration>) -> String {
    let old_after = old_after.map_or_else(String::new, |threshold| {
        format!(" --old-after {}", format_exact(threshold))
    });
    format!(
        "#!/bin/sh\n\
         {MARKER}\n\
         # <xbar.title>Local Servers</xbar.title>\n\
         # <xbar.version>v{version}</xbar.version>\n\
         # <xbar.author>Smyan Thota</xbar.author>\n\
         # <xbar.author.github>Smyan-Thota</xbar.author.github>\n\
         # <xbar.desc>Shows what is listening on local ports, who left it running, and lets you stop it.</xbar.desc>\n\
         # <xbar.abouturl>{repository}</xbar.abouturl>\n\
         # <swiftbar.hideRunInTerminal>true</swiftbar.hideRunInTerminal>\n\
         # <swiftbar.hideDisablePlugin>true</swiftbar.hideDisablePlugin>\n\
         # <swiftbar.refreshOnOpen>true</swiftbar.refreshOnOpen>\n\
         # <swiftbar.runInBash>false</swiftbar.runInBash>\n\
         exec {exe} menu{old_after}\n",
        version = env!("CARGO_PKG_VERSION"),
        repository = env!("CARGO_PKG_REPOSITORY"),
        exe = shell_quote(&exe.to_string_lossy()),
    )
}

/// Quotes a string for `/bin/sh` so it is passed through byte for byte.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = "/usr/local/bin/local-servers";

    fn plugin<'a>(directory: &'a Path, interval: &'a str) -> Plugin<'a> {
        Plugin {
            directory: Some(directory),
            interval,
            old_after: None,
            exe: Path::new(EXE),
        }
    }

    #[test]
    fn writes_an_executable_wrapper_named_for_its_interval() {
        let directory = tempfile::tempdir().unwrap();
        let path = install(&plugin(directory.path(), "30s")).unwrap();

        assert_eq!(path, directory.path().join("local-servers.30s.sh"));
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);

        let content = fs::read_to_string(&path).unwrap();
        assert!(content.starts_with("#!/bin/sh\n"));
        assert!(content.ends_with("exec '/usr/local/bin/local-servers' menu\n"));
        assert!(content.contains("<swiftbar.refreshOnOpen>true</swiftbar.refreshOnOpen>"));
    }

    #[test]
    fn reinstalling_replaces_the_previous_wrapper() {
        let directory = tempfile::tempdir().unwrap();
        let first = install(&plugin(directory.path(), "30s")).unwrap();
        let second = install(&plugin(directory.path(), "1m")).unwrap();

        assert!(!first.exists());
        assert!(second.exists());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn creates_a_missing_plugin_folder() {
        let parent = tempfile::tempdir().unwrap();
        let directory = parent.path().join("plugins/nested");
        assert!(install(&plugin(&directory, "30s")).unwrap().exists());
    }

    #[test]
    fn never_touches_files_it_did_not_create() {
        let directory = tempfile::tempdir().unwrap();
        let theirs = directory.path().join("local-servers.30s.sh");
        let unrelated = directory.path().join("weather.10m.sh");
        fs::write(&theirs, "#!/bin/sh\necho mine\n").unwrap();
        fs::write(&unrelated, format!("#!/bin/sh\n{MARKER}\n")).unwrap();

        let error = install(&plugin(directory.path(), "30s")).unwrap_err();
        assert!(error.to_string().contains("was not created by this tool"));
        assert_eq!(
            fs::read_to_string(&theirs).unwrap(),
            "#!/bin/sh\necho mine\n"
        );

        // A different interval installs alongside, and uninstall removes only
        // the wrapper this tool wrote.
        let ours = install(&plugin(directory.path(), "1m")).unwrap();
        assert_eq!(uninstall(Some(directory.path())).unwrap(), [ours]);
        assert!(theirs.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn uninstalling_from_an_empty_or_missing_folder_is_not_an_error() {
        let directory = tempfile::tempdir().unwrap();
        assert!(uninstall(Some(directory.path())).unwrap().is_empty());
        assert!(
            uninstall(Some(&directory.path().join("missing")))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn rejects_intervals_swiftbar_would_not_understand() {
        for interval in ["30s", "1m", "500ms", "2h", "1d"] {
            assert!(validate_interval(interval).is_ok(), "rejected `{interval}`");
        }
        for interval in ["", "s", "30", "0s", "30 s", "1.5m", "-5s", "5w", "5sec"] {
            assert!(
                validate_interval(interval).is_err(),
                "accepted `{interval}`"
            );
        }
    }

    #[test]
    fn passes_options_through_and_quotes_awkward_paths() {
        let content = script(
            Path::new("/Users/o'brien/My Tools/local-servers"),
            Some(Duration::from_secs(12 * 3_600)),
        );
        assert!(
            content.ends_with(
                "exec '/Users/o'\\''brien/My Tools/local-servers' menu --old-after 12h\n"
            )
        );
    }
}
