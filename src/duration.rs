//! Parsing and formatting of human-sized durations such as `90s` or `24h`.

use std::time::Duration;

const UNITS: [(&str, u64); 4] = [("d", 86_400), ("h", 3_600), ("m", 60), ("s", 1)];

/// Parses `30s`, `5m`, `24h`, `2d`, or a bare number of seconds.
pub fn parse(input: &str) -> Result<Duration, String> {
    let input = input.trim();
    let (digits, multiplier) = UNITS
        .iter()
        .find_map(|&(unit, seconds)| Some((input.strip_suffix(unit)?, seconds)))
        .unwrap_or((input, 1));
    digits
        .parse::<u64>()
        .ok()
        .and_then(|amount| amount.checked_mul(multiplier))
        .map(Duration::from_secs)
        .ok_or_else(|| format!("invalid duration `{input}` (try 30s, 5m, 24h or 2d)"))
}

/// Formats an age with its two most significant units: `4d 1h`, `3h 12m`, `45s`.
pub fn format_age(age: Duration) -> String {
    let total = age.as_secs();
    let (days, hours, minutes) = (total / 86_400, total % 86_400 / 3_600, total % 3_600 / 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{total}s")
    }
}

/// Formats a duration as the shortest exact `parse`-able string: `24h`, `90m`.
pub fn format_exact(duration: Duration) -> String {
    let total = duration.as_secs();
    UNITS
        .iter()
        .find(|&&(_, seconds)| total > 0 && total.is_multiple_of(seconds))
        .map_or_else(
            || format!("{total}s"),
            |&(unit, seconds)| format!("{}{unit}", total / seconds),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_unit() {
        assert_eq!(parse("45"), Ok(Duration::from_secs(45)));
        assert_eq!(parse("45s"), Ok(Duration::from_secs(45)));
        assert_eq!(parse("5m"), Ok(Duration::from_secs(300)));
        assert_eq!(parse("24h"), Ok(Duration::from_secs(86_400)));
        assert_eq!(parse(" 2d "), Ok(Duration::from_secs(172_800)));
    }

    #[test]
    fn rejects_garbage_and_overflow() {
        for input in [
            "",
            "h",
            "-5m",
            "1.5h",
            "5 m",
            "ten",
            "99999999999999999999d",
        ] {
            assert!(parse(input).is_err(), "accepted `{input}`");
        }
    }

    #[test]
    fn formats_ages_with_two_units() {
        let age = |secs| format_age(Duration::from_secs(secs));
        assert_eq!(age(0), "0s");
        assert_eq!(age(59), "59s");
        assert_eq!(age(60), "1m");
        assert_eq!(age(3_600 * 3 + 60 * 12 + 5), "3h 12m");
        assert_eq!(age(86_400 * 4 + 3_600), "4d 1h");
    }

    #[test]
    fn exact_format_round_trips() {
        for secs in [1, 30, 90, 300, 3_600, 86_400, 129_600] {
            let duration = Duration::from_secs(secs);
            assert_eq!(parse(&format_exact(duration)), Ok(duration));
        }
        assert_eq!(format_exact(Duration::from_secs(86_400)), "1d");
        assert_eq!(format_exact(Duration::from_secs(5_400)), "90m");
    }
}
