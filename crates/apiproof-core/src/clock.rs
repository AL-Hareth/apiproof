//! UTC timestamps for `x-meta.last_verified` and run log file names
//! (docs/SPEC.md §4.2, §14.6), written in-house to avoid a date crate.
//!
//! Callers pass the time in, so tests can use a fixed instant.

use std::time::{SystemTime, UNIX_EPOCH};

const SECONDS_PER_DAY: u64 = 86_400;

/// A UTC date and time with second precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UtcTime {
    year: i64,
    month: u32,
    day: u32,
    hour: u64,
    minute: u64,
    second: u64,
}

/// RFC 3339 with second precision: `2026-12-04T10:15:03Z`.
pub fn rfc3339(time: SystemTime) -> String {
    let utc = to_utc(time);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        utc.year, utc.month, utc.day, utc.hour, utc.minute, utc.second
    )
}

/// The same instant as a file name stem, with no colons (they aren't
/// allowed in Windows file names): `2026-12-04T10-15-03Z`.
pub fn file_stamp(time: SystemTime) -> String {
    let utc = to_utc(time);
    format!(
        "{:04}-{:02}-{:02}T{:02}-{:02}-{:02}Z",
        utc.year, utc.month, utc.day, utc.hour, utc.minute, utc.second
    )
}

/// Splits a time into its UTC calendar fields. Times before 1970 are
/// clamped to the epoch.
fn to_utc(time: SystemTime) -> UtcTime {
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs(),
        Err(_) => 0,
    };
    let days = (seconds / SECONDS_PER_DAY) as i64;
    let second_of_day = seconds % SECONDS_PER_DAY;
    let (year, month, day) = civil_from_days(days);
    UtcTime {
        year,
        month,
        day,
        hour: second_of_day / 3600,
        minute: second_of_day % 3600 / 60,
        second: second_of_day % 60,
    }
}

/// The proleptic Gregorian date `days` after 1970-01-01, using Howard
/// Hinnant's `civil_from_days` algorithm (eras of 400 years).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468; // days since 0000-03-01
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153; // 0 = March
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn formats_the_epoch() {
        assert_eq!(rfc3339(at(0)), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn formats_a_recent_time() {
        // 2026-12-02T10:15:00Z
        assert_eq!(rfc3339(at(1_796_206_500)), "2026-12-02T10:15:00Z");
        assert_eq!(file_stamp(at(1_796_206_500)), "2026-12-02T10-15-00Z");
    }

    #[test]
    fn handles_leap_days_and_year_ends() {
        // 2024-02-29T23:59:59Z
        assert_eq!(rfc3339(at(1_709_251_199)), "2024-02-29T23:59:59Z");
        // 2000-12-31T00:00:00Z (a leap year divisible by 400)
        assert_eq!(rfc3339(at(978_220_800)), "2000-12-31T00:00:00Z");
        // 2100-03-01T00:00:00Z (2100 is not a leap year)
        assert_eq!(rfc3339(at(4_107_542_400)), "2100-03-01T00:00:00Z");
    }

    #[test]
    fn clamps_times_before_the_epoch() {
        assert_eq!(
            rfc3339(UNIX_EPOCH - Duration::from_secs(5)),
            "1970-01-01T00:00:00Z"
        );
    }
}
