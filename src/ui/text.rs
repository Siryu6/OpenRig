//! Short texts shown to people: counts, sizes, dates

use chrono::{DateTime, Local};

/// "1 rig", "3 rigs": `word` takes an "s" unless `n` is one (any integer
/// type)
pub fn plural(n: impl std::fmt::Display, word: &str) -> String {
    let n = n.to_string();
    if n == "1" {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// Size for people: "512 B", "820 KB", "1.4 GB" (powers of 1000, like
/// drives and downloads are sold)
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    let unit = UNITS.get(unit).copied().unwrap_or_default();
    if value < 10.0 {
        format!("{value:.1} {unit}")
    } else {
        format!("{value:.0} {unit}")
    }
}

/// An RFC 3339 time ("2026-11-06T17:30:00Z") in local time
pub fn from_rfc3339(text: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.with_timezone(&Local))
}

/// A Unix time in seconds, in local time
pub fn from_timestamp(seconds: i64) -> Option<DateTime<Local>> {
    DateTime::from_timestamp(seconds, 0).map(|t| t.with_timezone(&Local))
}

/// "06/11/2026 18:30"
pub fn date_time(time: DateTime<Local>) -> String {
    time.format("%d/%m/%Y %H:%M").to_string()
}

/// "06/11/2026"
pub fn date(time: DateTime<Local>) -> String {
    time.format("%d/%m/%Y").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts() {
        assert_eq!(plural(1usize, "rig"), "1 rig");
        assert_eq!(plural(0, "rig"), "0 rigs");
        assert_eq!(plural(3u32, "model"), "3 models");
    }

    #[test]
    fn sizes() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(820_000), "820 KB");
        assert_eq!(size(1_400_000), "1.4 MB");
        assert_eq!(size(39_500_000), "40 MB");
        assert_eq!(size(2_300_000_000), "2.3 GB");
    }

    #[test]
    fn dates_read_both_forms() {
        let a = from_rfc3339("2026-11-06T17:30:00Z").unwrap();
        let b = from_timestamp(a.timestamp()).unwrap();
        assert_eq!(date_time(a), date_time(b));
        assert_eq!(date(a).len(), 10);
        assert!(from_rfc3339("yesterday").is_none());
    }
}
