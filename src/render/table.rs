//! The terminal table printed by `local-servers list`.

use std::fmt::Write as _;
use std::path::Path;

use crate::duration::format_age;
use crate::inspect::by_category;
use crate::model::{Category, Entry, Flag};
use crate::render::{tilde, truncate_start};

const HEADINGS: [&str; 7] = [
    "PORT",
    "NAME",
    "PID",
    "AGE",
    "STARTED BY",
    "FOLDER",
    "FLAGS",
];
const COLUMN_GAP: &str = "  ";
const MAX_FOLDER_CHARS: usize = 44;

const BOLD: &str = "\x1b[1m";
const YELLOW: &str = "\x1b[33m";
const RED: &str = "\x1b[31m";
const RESET: &str = "\x1b[0m";

pub struct Options<'a> {
    pub home: Option<&'a Path>,
    /// Include the "apps and system" section.
    pub all: bool,
    /// Emit ANSI colours.
    pub colour: bool,
}

pub fn render(entries: &[Entry], options: &Options<'_>) -> String {
    let mut categories = vec![Category::DevServer, Category::Leftover, Category::Tool];
    if options.all {
        categories.push(Category::System);
    }

    let sections: Vec<(Category, Vec<&Entry>)> = categories
        .into_iter()
        .map(|category| (category, by_category(entries, category).collect()))
        .filter(|(_, members): &(_, Vec<&Entry>)| !members.is_empty())
        .collect();
    if sections.is_empty() {
        return "Nothing is listening and nothing is left over.\n".to_owned();
    }

    // One set of widths for every section, so the columns line up throughout.
    let rows: Vec<Vec<[String; 7]>> = sections
        .iter()
        .map(|(_, members)| {
            members
                .iter()
                .map(|entry| row(entry, options.home))
                .collect()
        })
        .collect();
    let mut widths = HEADINGS.map(str::len);
    for cells in rows.iter().flatten() {
        for (width, cell) in widths.iter_mut().zip(cells) {
            *width = (*width).max(cell.chars().count());
        }
    }

    let mut out = String::new();
    for (index, ((category, members), rows)) in sections.iter().zip(&rows).enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let heading = category.heading();
        if options.colour {
            let _ = writeln!(out, "{BOLD}{heading}{RESET}");
        } else {
            let _ = writeln!(out, "{heading}");
        }
        write_row(&mut out, &HEADINGS.map(str::to_owned), &widths, None);
        for (entry, cells) in members.iter().zip(rows) {
            let colour = options.colour.then(|| flag_colour(&entry.flags)).flatten();
            write_row(&mut out, cells, &widths, colour);
        }
    }
    out
}

fn row(entry: &Entry, home: Option<&Path>) -> [String; 7] {
    let ports: Vec<String> = entry
        .ports()
        .iter()
        .map(|port| format!(":{port}"))
        .collect();
    let flags: Vec<&str> = entry.flags.iter().copied().map(Flag::label).collect();
    let or_dash = |text: String| {
        if text.is_empty() {
            "-".to_owned()
        } else {
            text
        }
    };
    [
        or_dash(ports.join(" ")),
        entry.name.clone(),
        entry.pid.to_string(),
        format_age(entry.age),
        or_dash(
            entry
                .launchd_label
                .as_ref()
                .map(|_| "launchd".to_owned())
                .or_else(|| entry.launcher.clone())
                .unwrap_or_default(),
        ),
        or_dash(
            entry
                .cwd
                .as_deref()
                .map(|cwd| truncate_start(&tilde(cwd, home), MAX_FOLDER_CHARS))
                .unwrap_or_default(),
        ),
        flags.join(", "),
    ]
}

fn flag_colour(flags: &[Flag]) -> Option<&'static str> {
    match flags {
        [] => None,
        flags if flags.iter().any(|flag| flag.is_severe()) => Some(RED),
        _ => Some(YELLOW),
    }
}

/// Writes one indented, padded row. Only the last column (flags) is coloured,
/// and it is never padded, so lines carry no trailing whitespace.
fn write_row(out: &mut String, cells: &[String; 7], widths: &[usize; 7], colour: Option<&str>) {
    let mut line = String::from(COLUMN_GAP);
    let last = cells.len() - 1;
    for (index, (cell, width)) in cells.iter().zip(widths).enumerate() {
        if index == last {
            match colour {
                Some(colour) if !cell.is_empty() => {
                    let _ = write!(line, "{colour}{cell}{RESET}");
                }
                _ => line.push_str(cell),
            }
        } else {
            let padding = width.saturating_sub(cell.chars().count());
            line.push_str(cell);
            line.push_str(&" ".repeat(padding));
            line.push_str(COLUMN_GAP);
        }
    }
    out.push_str(line.trim_end());
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::fixtures::sample;

    fn plain(entries: &[Entry], all: bool) -> String {
        render(
            entries,
            &Options {
                home: Some(Path::new("/Users/me")),
                all,
                colour: false,
            },
        )
    }

    fn leftover() -> Entry {
        Entry {
            pid: 77,
            category: Category::Leftover,
            name: "cursor-agent".to_owned(),
            listeners: Vec::new(),
            cwd: None,
            launcher: None,
            flags: vec![Flag::Old],
            ..sample()
        }
    }

    #[test]
    fn aligns_columns_across_sections() {
        let expected = "\
DEV SERVERS
  PORT   NAME          PID   AGE    STARTED BY  FOLDER       FLAGS
  :3005  vite          4242  1d 1h  Grok        ~/code/shop  open to network, old

LEFTOVERS WITH NO PORT
  PORT   NAME          PID   AGE    STARTED BY  FOLDER       FLAGS
  -      cursor-agent  77    1d 1h  -           -            old
";
        assert_eq!(plain(&[sample(), leftover()], false), expected);
    }

    #[test]
    fn hides_the_system_section_unless_asked() {
        let system = Entry {
            category: Category::System,
            name: "ControlCenter".to_owned(),
            flags: Vec::new(),
            ..sample()
        };
        let entries = [system];
        assert_eq!(
            plain(&entries, false),
            "Nothing is listening and nothing is left over.\n"
        );
        assert!(plain(&entries, true).starts_with("APPS AND SYSTEM\n"));
    }

    #[test]
    fn says_so_when_there_is_nothing_to_show() {
        assert_eq!(
            plain(&[], true),
            "Nothing is listening and nothing is left over.\n"
        );
    }

    #[test]
    fn labels_launchd_jobs_and_never_leaves_trailing_whitespace() {
        let job = Entry {
            launchd_label: Some("homebrew.mxcl.postgresql@18".to_owned()),
            flags: Vec::new(),
            ..sample()
        };
        let table = plain(&[job], false);
        assert!(table.contains("  launchd  "));
        assert!(table.lines().all(|line| line == line.trim_end()));
    }

    #[test]
    fn colours_only_when_asked() {
        let options = |colour| Options {
            home: None,
            all: false,
            colour,
        };
        let entries = [sample()];
        assert!(!render(&entries, &options(false)).contains('\x1b'));

        let coloured = render(&entries, &options(true));
        assert!(coloured.contains(&format!("{BOLD}DEV SERVERS{RESET}")));
        assert!(coloured.contains(&format!("{YELLOW}open to network, old{RESET}")));
    }
}
