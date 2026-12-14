//! Output formats: a terminal table, JSON, and the SwiftBar menu.

pub mod json;
pub mod swiftbar;
pub mod table;

use std::path::Path;

/// Abbreviates the home directory to `~`.
pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// Shortens text to at most `max` characters, marking the cut.
pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}\u{2026}")
}

/// Shortens text to at most `max` characters, keeping the end. The tail of
/// a path is the part that tells projects apart.
pub fn truncate_start(text: &str, max: usize) -> String {
    let length = text.chars().count();
    if length <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().skip(length - max.saturating_sub(1)).collect();
    format!("\u{2026}{kept}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_end_of_long_paths() {
        assert_eq!(truncate_start("~/code/app", 20), "~/code/app");
        assert_eq!(
            truncate_start("~/a/very/long/path/to/app", 12),
            "\u{2026}path/to/app"
        );
        assert_eq!(truncate_start("d\u{e9}j\u{e0} vu", 4), "\u{2026} vu");
    }

    #[test]
    fn abbreviates_only_paths_inside_home() {
        let home = Some(Path::new("/Users/me"));
        assert_eq!(tilde(Path::new("/Users/me"), home), "~");
        assert_eq!(tilde(Path::new("/Users/me/code/app"), home), "~/code/app");
        assert_eq!(
            tilde(Path::new("/Users/merlin/app"), home),
            "/Users/merlin/app"
        );
        assert_eq!(tilde(Path::new("/tmp/x"), home), "/tmp/x");
        assert_eq!(tilde(Path::new("/Users/me/x"), None), "/Users/me/x");
    }

    #[test]
    fn truncates_on_character_boundaries() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("exactly-10", 10), "exactly-10");
        assert_eq!(truncate("a longer line", 6), "a lon\u{2026}");
        assert_eq!(truncate("h\u{e9}llo w\u{f6}rld", 5), "h\u{e9}ll\u{2026}");
    }
}
