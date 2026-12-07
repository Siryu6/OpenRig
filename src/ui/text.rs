//! Short texts shown to people: counts, sizes, dates, frequencies, times
//! and levels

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

/// "0.25 Hz", "4.5 Hz", "720 Hz", "2.4 kHz": an LFO's rate keeps its
/// decimals
pub fn hertz(f: f32) -> String {
    if f < 0.995 {
        format!("{f:.2} Hz")
    } else if f < 9.95 {
        format!("{f:.1} Hz")
    } else if f.round() < 1000.0 {
        format!("{f:.0} Hz")
    } else {
        format!("{:.1} kHz", f / 1000.0)
    }
}

/// "250 ms", "1.2 s"
pub fn seconds(t: f32) -> String {
    if (t * 1000.0).round() < 1000.0 {
        format!("{:.0} ms", t * 1000.0)
    } else {
        format!("{t:.1} s")
    }
}

/// A gain: "+3.0 dB", "-12.5 dB", "0.0 dB" (never "-0.0")
pub fn decibels(db: f32) -> String {
    let db = (db * 10.0).round() / 10.0 + 0.0;
    format!("{}{db:.1} dB", if db > 0.0 { "+" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_switch_where_the_rounding_does() {
        assert_eq!(hertz(0.25), "0.25 Hz");
        assert_eq!(hertz(4.5), "4.5 Hz");
        assert_eq!(hertz(720.4), "720 Hz");
        assert_eq!(hertz(999.7), "1.0 kHz");
        assert_eq!(hertz(2400.0), "2.4 kHz");
        assert_eq!(seconds(0.25), "250 ms");
        assert_eq!(seconds(0.9996), "1.0 s");
        assert_eq!(seconds(1.24), "1.2 s");
        assert_eq!(decibels(3.0), "+3.0 dB");
        assert_eq!(decibels(-12.46), "-12.5 dB");
        assert_eq!(decibels(-0.04), "0.0 dB");
    }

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
