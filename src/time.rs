//! Wall-clock time as Unix seconds, shown as UTC ISO 8601 so no time zone
//! database is needed.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Seconds in a minute, for the `--expires` and `--drain` options.
pub const MINUTE: u64 = 60;

const DAY: u64 = 86_400;

/// The current time in Unix seconds (0 if the clock reads before the epoch).
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `minutes` from `from`, in Unix seconds.
pub fn after_minutes(from: u64, minutes: u32) -> u64 {
    from.saturating_add(u64::from(minutes) * MINUTE)
}

/// The proleptic Gregorian (year, month, day) of `days` since 1970-01-01.
///
/// Howard Hinnant's `civil_from_days`, from "chrono-Compatible Low-Level Date
/// Algorithms" (<https://howardhinnant.github.io/date_algorithms.html>).
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let day = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = yoe + era * 400 + i64::from(month <= 2);
    // Both are in range by the bounds above, so the casts cannot truncate.
    (year, month as u32, day as u32)
}

/// Splits Unix seconds into a UTC date and time of day.
fn fields(secs: u64) -> (i64, u32, u32, u64, u64, u64) {
    // Cannot wrap: any u64 divided by DAY is far below i64::MAX.
    let days = (secs / DAY) as i64;
    let (y, mo, d) = civil_from_days(days);
    let rem = secs % DAY;
    (y, mo, d, rem / 3600, rem / 60 % 60, rem % 60)
}

/// `secs` as UTC ISO 8601, `2026-12-07T09:30:00Z`.
pub fn iso8601(secs: u64) -> String {
    let (y, mo, d, h, mi, s) = fields(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// `secs` as compact UTC ISO 8601 for ids, `20261207T093000Z`.
pub fn compact(secs: u64) -> String {
    let (y, mo, d, h, mi, s) = fields(secs);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

/// `duration` in whole seconds, rounded up.
pub fn whole_secs(duration: Duration) -> u64 {
    let more = u64::from(duration.subsec_nanos() > 0);
    duration.as_secs().saturating_add(more)
}

/// `secs` as the most that something can last, exact to the second: `45s`, `5m`,
/// `4m58s`.
pub fn at_most(secs: u64) -> String {
    match (secs / MINUTE, secs % MINUTE) {
        (0, secs) => format!("{secs}s"),
        (minutes, 0) => format!("{minutes}m"),
        (minutes, secs) => format!("{minutes}m{secs:02}s"),
    }
}

/// `secs` as a short duration of its two largest units, for a table: `45s`,
/// `12m`, `3h05m`, `2d04h`.
pub fn short_duration(secs: u64) -> String {
    const HOUR: u64 = 60 * MINUTE;
    match secs {
        0..MINUTE => format!("{secs}s"),
        MINUTE..HOUR => format!("{}m", secs / MINUTE),
        HOUR..DAY => format!("{}h{:02}m", secs / HOUR, secs % HOUR / MINUTE),
        _ => format!("{}d{:02}h", secs / DAY, secs % DAY / HOUR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_duration_drops_what_is_below_its_units() {
        for (secs, short) in [
            (0, "0s"),
            (59, "59s"),
            (60, "1m"),
            (3599, "59m"),
            (3600, "1h00m"),
            (86_399, "23h59m"),
            (86_400, "1d00h"),
            (187_200, "2d04h"),
        ] {
            assert_eq!(short_duration(secs), short);
        }
    }

    #[test]
    fn a_bound_is_never_rounded_down() {
        for (secs, said) in [
            (0, "0s"),
            (59, "59s"),
            (60, "1m"),
            (61, "1m01s"),
            (298, "4m58s"),
            (330, "5m30s"),
            (3600, "60m"),
        ] {
            assert_eq!(at_most(secs), said);
        }
        for (millis, secs) in [(0, 0), (1, 1), (1000, 1), (1001, 2)] {
            assert_eq!(whole_secs(Duration::from_millis(millis)), secs);
        }
    }

    // Known values: `date -u -d @SECS` on GNU coreutils.
    #[test]
    fn civil_from_days_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(-719_468), (0, 3, 1));
        assert_eq!(civil_from_days(789), (1972, 2, 29));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(civil_from_days(11_017), (2000, 3, 1));
        assert_eq!(civil_from_days(47_482), (2100, 1, 1));
        // 2100 is a century year not divisible by 400: no 29 February.
        assert_eq!(civil_from_days(47_540), (2100, 2, 28));
        assert_eq!(civil_from_days(47_541), (2100, 3, 1));
        assert_eq!(civil_from_days(2_932_896), (9999, 12, 31));
    }

    #[test]
    fn iso8601_known_times() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso8601(1_709_251_199), "2024-02-29T23:59:59Z");
        assert_eq!(iso8601(1_709_251_200), "2024-03-01T00:00:00Z");
        assert_eq!(iso8601(4_102_444_800), "2100-01-01T00:00:00Z");
        assert_eq!(iso8601(4_107_542_399), "2100-02-28T23:59:59Z");
        assert_eq!(iso8601(4_107_542_400), "2100-03-01T00:00:00Z");
        assert_eq!(iso8601(253_402_300_799), "9999-12-31T23:59:59Z");
        assert_eq!(compact(1_709_251_199), "20240229T235959Z");
    }

    #[test]
    fn iso8601_does_not_panic_at_the_end_of_time() {
        let s = iso8601(u64::MAX);
        assert!(s.ends_with('Z'), "{s}");
    }

    #[test]
    fn after_minutes_saturates() {
        assert_eq!(after_minutes(100, 2), 220);
        assert_eq!(after_minutes(u64::MAX, 1), u64::MAX);
    }
}
