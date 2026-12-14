//! The SwiftBar (and xbar) menu.
//!
//! The plugin format is line based: a header, `---`, then one menu item per
//! line with ` | key=value` parameters. A `--` prefix nests an item one level
//! deeper. See <https://github.com/swiftbar/SwiftBar#plugin-api>.

use std::fmt::Write as _;
use std::path::Path;

use crate::duration::format_age;
use crate::inspect::by_category;
use crate::model::{Category, Entry, Flag};
use crate::render::{tilde, truncate};

/// `light,dark` colour pairs.
const ORANGE: &str = "#b25000,#ffb340";
const RED: &str = "#c0392b,#ff6b5e";
const DIM: &str = "#6e6e73,#98989d";

/// Keeps SwiftBar from reading `:8080:` as an SF Symbol or emoji name.
const LITERAL: &str = "symbolize=false emojize=false";

const MAX_COMMAND_CHARS: usize = 150;
const MAX_PORTS_IN_TITLE: usize = 3;

/// Everything the menu needs besides the entries themselves.
pub struct Context<'a> {
    /// Path of this executable, which the Stop items call back into.
    pub exe: &'a Path,
    pub home: Option<&'a Path>,
    /// Formats a Unix timestamp in local time.
    pub local_time: &'a dyn Fn(u64) -> Option<String>,
}

pub fn render(entries: &[Entry], context: &Context<'_>) -> String {
    let mut menu = Menu {
        out: String::new(),
        context,
    };
    menu.header(entries);
    for category in [Category::DevServer, Category::Leftover, Category::Tool] {
        menu.separator(0);
        menu.section(entries, category);
    }
    menu.separator(0);
    menu.system_section(entries);
    menu.footer();
    menu.out
}

struct Menu<'a> {
    out: String,
    context: &'a Context<'a>,
}

impl Menu<'_> {
    /// Writes one menu line at the given nesting depth.
    fn line(&mut self, depth: usize, text: &str, params: &str) {
        let indent = "--".repeat(depth);
        let text = clean(text);
        if params.is_empty() {
            let _ = writeln!(self.out, "{indent}{text}");
        } else {
            let _ = writeln!(self.out, "{indent}{text} | {params}");
        }
    }

    fn separator(&mut self, depth: usize) {
        let _ = writeln!(self.out, "{}---", "--".repeat(depth));
    }

    fn header(&mut self, entries: &[Entry]) {
        let dev_servers = by_category(entries, Category::DevServer).count();
        let params = if entries.iter().any(Entry::needs_attention) {
            format!("sfimage=exclamationmark.triangle.fill sfcolor={ORANGE}")
        } else {
            "sfimage=server.rack".to_owned()
        };
        self.line(0, &dev_servers.to_string(), &params);
    }

    fn section(&mut self, entries: &[Entry], category: Category) {
        let members: Vec<&Entry> = by_category(entries, category).collect();
        self.line(
            0,
            &format!("{} ({})", category.heading(), members.len()),
            &format!("size=11 color={DIM}"),
        );
        if members.is_empty() {
            self.line(0, "None", &format!("color={DIM}"));
        }
        for entry in members {
            self.entry(0, entry);
        }
    }

    /// The system section is collapsed into a submenu: it is mostly noise.
    fn system_section(&mut self, entries: &[Entry]) {
        let members: Vec<&Entry> = by_category(entries, Category::System).collect();
        self.line(0, &format!("Apps and system ({})", members.len()), "");
        for entry in members {
            self.entry(1, entry);
        }
    }

    fn entry(&mut self, depth: usize, entry: &Entry) {
        let colour = match entry.flags.as_slice() {
            [] => String::new(),
            flags if flags.iter().any(|flag| flag.is_severe()) => format!(" color={RED}"),
            _ => format!(" color={ORANGE}"),
        };
        self.line(
            depth,
            &title(entry, self.context.home),
            &format!("font=Menlo size=12{colour} {LITERAL}"),
        );

        let detail = depth + 1;
        for text in self.details(entry) {
            self.line(
                detail,
                &text,
                &format!("font=Menlo size=11 color={DIM} {LITERAL}"),
            );
        }
        if entry.category == Category::System {
            return;
        }

        self.separator(detail);
        if entry.category == Category::DevServer
            && let Some(port) = entry.ports().first()
        {
            let url = format!("http://localhost:{port}");
            self.line(
                detail,
                &format!("Open {url}"),
                &format!("href={url} {LITERAL}"),
            );
        }
        if let Some(folder) = entry.cwd.as_deref().and_then(quotable) {
            self.line(
                detail,
                "Show folder in Finder",
                &format!("bash=/usr/bin/open param1=\"{folder}\" terminal=false"),
            );
        }
        let stop = format!(
            "bash=\"{}\" param1=stop param2={} param3=--started param4={} param5=--notify",
            self.context.exe.display(),
            entry.pid,
            entry.started,
        );
        self.line(
            detail,
            "Stop",
            &format!("{stop} terminal=false refresh=true"),
        );
        self.line(
            detail,
            "Force stop",
            &format!("{stop} param6=--force terminal=false refresh=true color={RED}"),
        );
    }

    fn details(&self, entry: &Entry) -> Vec<String> {
        let mut lines = Vec::new();

        let started = (self.context.local_time)(entry.started.secs)
            .map_or_else(String::new, |time| format!(" \u{b7} started {time}"));
        lines.push(format!("pid {}{started}", entry.pid));

        if let Some(cwd) = &entry.cwd {
            lines.push(format!("folder: {}", tilde(cwd, self.context.home)));
        }
        if !entry.listeners.is_empty() {
            lines.push(format!("listening: {}", entry.bindings().join(", ")));
        }
        lines.push(match (&entry.launchd_label, &entry.parent_name) {
            (Some(label), _) => format!("parent: launchd job {label}"),
            (None, _) if entry.ppid == 1 => "parent: none (orphaned)".to_owned(),
            (None, Some(parent)) => format!("parent: {parent} (pid {})", entry.ppid),
            (None, None) => format!("parent: pid {}", entry.ppid),
        });
        lines.push(truncate(&entry.command(), MAX_COMMAND_CHARS));
        lines
    }

    fn footer(&mut self) {
        self.separator(0);
        self.line(
            0,
            "Only your own processes are shown",
            &format!("size=11 color={DIM}"),
        );
        self.line(0, "Refresh", "refresh=true");
    }
}

/// `:3005   vite · shop · 1d 1h · via Grok   [open to network, old]`
fn title(entry: &Entry, home: Option<&Path>) -> String {
    let mut title = String::new();

    let ports = entry.ports();
    if !ports.is_empty() {
        let shown: Vec<String> = ports
            .iter()
            .take(MAX_PORTS_IN_TITLE)
            .map(|port| format!(":{port}"))
            .collect();
        title.push_str(&shown.join(" "));
        if ports.len() > MAX_PORTS_IN_TITLE {
            let _ = write!(title, " +{}", ports.len() - MAX_PORTS_IN_TITLE);
        }
        title.push_str("   ");
    }

    let mut parts = vec![entry.name.clone()];
    if let Some(folder) = project_folder(entry, home) {
        parts.push(folder);
    }
    parts.push(format_age(entry.age));
    if let Some(launcher) = &entry.launcher {
        parts.push(format!("via {launcher}"));
    }
    title.push_str(&parts.join(" \u{b7} "));

    if !entry.flags.is_empty() {
        let labels: Vec<&str> = entry.flags.iter().copied().map(Flag::label).collect();
        let _ = write!(title, "   [{}]", labels.join(", "));
    }
    title
}

/// The last component of the working directory, when it says something.
pub fn project_folder(entry: &Entry, home: Option<&Path>) -> Option<String> {
    let cwd = entry.cwd.as_deref()?;
    if cwd == Path::new("/") || home == Some(cwd) {
        return None;
    }
    Some(cwd.file_name()?.to_string_lossy().into_owned())
}

/// A path that can sit inside a double-quoted parameter and is worth opening.
fn quotable(path: &Path) -> Option<&str> {
    path.to_str()
        .filter(|text| *text != "/" && !text.contains(['"', '\n']))
}

/// Makes text safe for a menu line: a pipe would start the parameter list
/// and a line break would start a new item.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '|' => '\u{a6}',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::fixtures::sample;

    fn menu(entries: &[Entry]) -> String {
        render(
            entries,
            &Context {
                exe: Path::new("/usr/local/bin/local-servers"),
                home: Some(Path::new("/Users/me")),
                local_time: &|_| Some("Thu Dec 10 12:42".to_owned()),
            },
        )
    }

    #[test]
    fn renders_a_flagged_dev_server_with_its_details_and_actions() {
        let expected = "\
1 | sfimage=exclamationmark.triangle.fill sfcolor=#b25000,#ffb340
---
DEV SERVERS (1) | size=11 color=#6e6e73,#98989d
:3005   vite \u{b7} shop \u{b7} 1d 1h \u{b7} via Grok   [open to network, old] | font=Menlo size=12 color=#b25000,#ffb340 symbolize=false emojize=false
--pid 4242 \u{b7} started Thu Dec 10 12:42 | font=Menlo size=11 color=#6e6e73,#98989d symbolize=false emojize=false
--folder: ~/code/shop | font=Menlo size=11 color=#6e6e73,#98989d symbolize=false emojize=false
--listening: *:3005 | font=Menlo size=11 color=#6e6e73,#98989d symbolize=false emojize=false
--parent: zsh (pid 500) | font=Menlo size=11 color=#6e6e73,#98989d symbolize=false emojize=false
--node /Users/me/code/shop/node_modules/vite/bin/vite.js --host 0.0.0.0 | font=Menlo size=11 color=#6e6e73,#98989d symbolize=false emojize=false
-----
--Open http://localhost:3005 | href=http://localhost:3005 symbolize=false emojize=false
--Show folder in Finder | bash=/usr/bin/open param1=\"/Users/me/code/shop\" terminal=false
--Stop | bash=\"/usr/local/bin/local-servers\" param1=stop param2=4242 param3=--started param4=1765400556.000123 param5=--notify terminal=false refresh=true
--Force stop | bash=\"/usr/local/bin/local-servers\" param1=stop param2=4242 param3=--started param4=1765400556.000123 param5=--notify param6=--force terminal=false refresh=true color=#c0392b,#ff6b5e
---
LEFTOVERS WITH NO PORT (0) | size=11 color=#6e6e73,#98989d
None | color=#6e6e73,#98989d
---
AGENTS AND TOOLS (0) | size=11 color=#6e6e73,#98989d
None | color=#6e6e73,#98989d
---
Apps and system (0)
---
Only your own processes are shown | size=11 color=#6e6e73,#98989d
Refresh | refresh=true
";
        assert_eq!(menu(&[sample()]), expected);
    }

    #[test]
    fn shows_a_calm_icon_when_nothing_needs_attention() {
        let calm = Entry {
            flags: Vec::new(),
            ..sample()
        };
        assert!(menu(&[calm]).starts_with("1 | sfimage=server.rack\n"));
        assert!(menu(&[]).starts_with("0 | sfimage=server.rack\n"));
    }

    #[test]
    fn marks_a_deleted_binary_in_red() {
        let broken = Entry {
            flags: vec![Flag::BinaryDeleted],
            ..sample()
        };
        let menu = menu(&[broken]);
        let title = menu.lines().find(|line| line.starts_with(":3005")).unwrap();
        assert!(title.contains("[binary deleted]"));
        assert!(title.contains(&format!("color={RED}")));
    }

    #[test]
    fn nests_system_entries_and_gives_them_no_stop_action() {
        let system = Entry {
            category: Category::System,
            name: "ControlCenter".to_owned(),
            flags: Vec::new(),
            ..sample()
        };
        let menu = menu(&[system]);
        assert!(menu.contains("\nApps and system (1)\n--:3005   ControlCenter"));
        assert!(menu.contains("\n----pid 4242"));
        assert!(!menu.contains("Stop"));
        assert!(menu.starts_with("0 | sfimage=server.rack\n"));
    }

    #[test]
    fn describes_orphans_and_launchd_jobs() {
        let orphan = Entry {
            category: Category::Leftover,
            ppid: 1,
            parent_name: Some("launchd".to_owned()),
            listeners: Vec::new(),
            ..sample()
        };
        let orphan_menu = menu(std::slice::from_ref(&orphan));
        assert!(orphan_menu.contains("--parent: none (orphaned)"));
        assert!(orphan_menu.contains("\nvite \u{b7} shop"));
        assert!(!orphan_menu.contains("Open http"));
        assert!(!orphan_menu.contains("listening:"));

        let job = Entry {
            launchd_label: Some("homebrew.mxcl.postgresql@18".to_owned()),
            ..orphan
        };
        assert!(menu(&[job]).contains("--parent: launchd job homebrew.mxcl.postgresql@18"));
    }

    #[test]
    fn neutralises_characters_that_would_break_the_menu_format() {
        let hostile = Entry {
            name: "evil | bash=/bin/rm".to_owned(),
            argv: vec!["sh".to_owned(), "-c".to_owned(), "a | b\nc".to_owned()],
            cwd: Some("/tmp/has\"quote".into()),
            ..sample()
        };
        let menu = menu(&[hostile]);
        assert!(menu.contains("evil \u{a6} bash=/bin/rm"));
        assert!(menu.contains("--sh -c a \u{a6} b c |"));
        assert!(!menu.contains("Show folder in Finder"));
        // Every line still has at most one parameter separator.
        assert!(menu.lines().all(|line| line.matches(" | ").count() <= 1));
    }

    #[test]
    fn summarises_many_ports() {
        let mut busy = sample();
        busy.listeners = (8000..8005)
            .map(|port| crate::model::Listener {
                port,
                addr: std::net::Ipv4Addr::LOCALHOST.into(),
            })
            .collect();
        assert!(menu(&[busy]).contains("\n:8000 :8001 :8002 +2   vite"));
    }
}
