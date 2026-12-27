//! OLE Automation dates, Unix milliseconds and UTC timestamps, without a date crate.
//!
//! Task Scheduler's COM properties (`LastRunTime`, `NextRunTime`) are OLE Automation dates: days
//! since 1899-12-30 with the fraction of the day, in **local** time. The old PowerShell health read
//! converted them to UTC (`ToUniversalTime()`), treated a year before 2000 as "never", and reported
//! Unix milliseconds. `ole_local_to_unix_ms` is the same conversion on the Windows build; the pure
//! arithmetic here is tested on every platform.

use std::time::{SystemTime, UNIX_EPOCH};

/// Days between 1899-12-30 (the OLE epoch) and 1970-01-01 (the Unix epoch).
pub const OLE_UNIX_EPOCH_DAYS: f64 = 25_569.0;

/// 2000-01-01T00:00:00Z in Unix milliseconds. Task Scheduler reports 1899-12-30 or 1999-11-30 for
/// "never run"; the old health read omitted any moment whose year was before 2000.
pub const Y2K_UNIX_MS: i64 = 946_684_800_000;

/// Convert an OLE Automation date, **as if it were UTC**, to Unix milliseconds.
pub fn ole_days_to_unix_ms(ole: f64) -> i64 {
    ((ole - OLE_UNIX_EPOCH_DAYS) * 86_400_000.0).round() as i64
}

/// The pure "never run" rule: a Unix millisecond before 2000-01-01 is absent, not a moment.
pub fn is_never_moment(unix_ms: i64) -> bool {
    unix_ms < Y2K_UNIX_MS
}

/// Break a Unix millisecond into `(year, month, day, hour, minute, second, millisecond)` in UTC.
pub fn utc_parts(unix_ms: i64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let days = unix_ms.div_euclid(86_400_000);
    let rem = unix_ms.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let hour = (rem / 3_600_000) as u32;
    let minute = ((rem % 3_600_000) / 60_000) as u32;
    let second = ((rem % 60_000) / 1_000) as u32;
    let millis = (rem % 1_000) as u32;
    (year, month, day, hour, minute, second, millis)
}

/// `YYYY-MM-DDTHH:MM:SSZ` for a Unix millisecond instant (UTC).
pub fn unix_ms_to_iso_utc(unix_ms: i64) -> String {
    let (year, month, day, hour, minute, second, _) = utc_parts(unix_ms);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// `YYYY-MM-DDTHH:MM:SS` for a local wall-clock moment, the Task Scheduler `StartBoundary` shape.
pub fn iso_local_from_parts(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> String {
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

/// Unix milliseconds for a `SystemTime`.
pub fn system_time_to_unix_ms(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_millis() as i64,
        Err(error) => -(error.duration().as_millis() as i64),
    }
}

/// The current instant in Unix milliseconds.
pub fn now_unix_ms() -> i64 {
    system_time_to_unix_ms(SystemTime::now())
}

/// The current instant as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now_iso_utc() -> String {
    unix_ms_to_iso_utc(now_unix_ms())
}

/// Howard Hinnant's civil-from-days: days since 1970-01-01 to a proleptic Gregorian date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (year + i64::from(month <= 2), month, day)
}

/// Inverse of [`civil_from_days`]: a proleptic Gregorian date to days since 1970-01-01.
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = (year - era * 400) as u64;
    let month = month as u64;
    let day = day as u64;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

#[cfg(windows)]
mod windows_time {
    use super::*;
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::Foundation::SYSTEMTIME;
    use windows::Win32::System::SystemInformation::GetLocalTime;
    use windows::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};

    const FILETIME_UNIX_EPOCH_100NS: i64 = 116_444_736_000_000_000;

    /// Convert a Task Scheduler OLE date (local wall-clock time) to Unix milliseconds.
    ///
    /// The date is split into a local `SYSTEMTIME`, converted to UTC by the OS time-zone rules
    /// (`TzSpecificLocalTimeToSystemTime`, the API `DateTime.ToUniversalTime()` uses), then to a
    /// `FILETIME` and Unix milliseconds. Returns `None` for an invalid moment or the "never run"
    /// sentinel (before 2000).
    pub fn ole_local_to_unix_ms(ole: f64) -> Option<i64> {
        if !ole.is_finite() {
            return None;
        }
        // Bound the value to a sane year range before doing integer arithmetic.
        if !(1.0..=100_000.0).contains(&ole) {
            return None;
        }
        let total_ms = ((ole - OLE_UNIX_EPOCH_DAYS) * 86_400_000.0).round() as i64;
        let days = total_ms.div_euclid(86_400_000);
        let rem = total_ms.rem_euclid(86_400_000);
        let (year, month, day) = civil_from_days(days);
        if !(1601..=9999).contains(&year) {
            return None;
        }
        let local = SYSTEMTIME {
            wYear: year as u16,
            wMonth: month as u16,
            wDayOfWeek: 0,
            wDay: day as u16,
            wHour: (rem / 3_600_000) as u16,
            wMinute: ((rem % 3_600_000) / 60_000) as u16,
            wSecond: ((rem % 60_000) / 1_000) as u16,
            wMilliseconds: (rem % 1_000) as u16,
        };
        let mut utc = SYSTEMTIME::default();
        if unsafe { TzSpecificLocalTimeToSystemTime(None, &local, &mut utc) }.is_err() {
            return None;
        }
        let mut file_time = FILETIME::default();
        if unsafe { SystemTimeToFileTime(&utc, &mut file_time) }.is_err() {
            return None;
        }
        let ticks = ((file_time.dwHighDateTime as u64) << 32) | file_time.dwLowDateTime as u64;
        let unix_ms = (ticks as i64 - FILETIME_UNIX_EPOCH_100NS) / 10_000;
        if is_never_moment(unix_ms) {
            return None;
        }
        Some(unix_ms)
    }

    /// The current local wall-clock time as a Task Scheduler `StartBoundary` string.
    pub fn local_start_boundary_now() -> String {
        let local = unsafe { GetLocalTime() };
        iso_local_from_parts(
            local.wYear as i64,
            local.wMonth as u32,
            local.wDay as u32,
            local.wHour as u32,
            local.wMinute as u32,
            local.wSecond as u32,
        )
    }
}

#[cfg(windows)]
pub use windows_time::{local_start_boundary_now, ole_local_to_unix_ms};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ole_epoch_is_the_unix_epoch() {
        assert_eq!(ole_days_to_unix_ms(OLE_UNIX_EPOCH_DAYS), 0);
        assert_eq!(ole_days_to_unix_ms(OLE_UNIX_EPOCH_DAYS + 1.0), 86_400_000);
    }

    #[test]
    fn ole_known_date_matches_expected_unix_ms() {
        // 2026-12-27T00:00:00Z: days since 1899-12-30 = 46383 (2026-12-27 is 20884 days after 1970-01-01).
        let days = days_from_civil(2026, 12, 27) as f64 + OLE_UNIX_EPOCH_DAYS;
        assert_eq!(ole_days_to_unix_ms(days), 1_798_329_600_000);
        let (year, month, day, _, _, _, _) = utc_parts(1_798_329_600_000);
        assert_eq!((year, month, day), (2026, 12, 27));
    }

    #[test]
    fn iso_formatting_is_utc_and_zero_padded() {
        assert_eq!(unix_ms_to_iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            unix_ms_to_iso_utc(1_798_329_600_000),
            "2026-12-27T00:00:00Z"
        );
        assert_eq!(
            unix_ms_to_iso_utc(1_798_329_600_000 + 3_661_000),
            "2026-12-27T01:01:01Z"
        );
        assert_eq!(unix_ms_to_iso_utc(951_782_400_000), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn civil_round_trips() {
        for (year, month, day) in [
            (1970, 1, 1),
            (1999, 12, 31),
            (2000, 2, 29),
            (2026, 12, 27),
            (2100, 3, 1),
        ] {
            let days = days_from_civil(year, month, day);
            assert_eq!(civil_from_days(days), (year, month, day));
        }
    }

    #[test]
    fn never_run_is_anything_before_2000() {
        assert!(is_never_moment(ole_days_to_unix_ms(0.0))); // 1899-12-30
        assert!(is_never_moment(ole_days_to_unix_ms(36_524.0))); // 1999-12-31
        assert!(!is_never_moment(ole_days_to_unix_ms(36_526.0))); // 2000-01-02
        assert!(!is_never_moment(Y2K_UNIX_MS));
    }

    #[test]
    fn local_boundary_string_shape() {
        assert_eq!(
            iso_local_from_parts(2026, 1, 2, 3, 4, 5),
            "2026-01-02T03:04:05"
        );
    }
}
