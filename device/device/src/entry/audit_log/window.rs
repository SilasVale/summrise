//! The hub audit index's window and day readouts: the console's `audit/window.rs` ported
//! without the retired channel-boundary and fleet-window machinery.
//!
//! One backwards scan from local midnight proves the day's buckets ([`DayRead`]) and a chosen
//! range ([`RangeRead`]). The rows are the hub's own audit index; the rules are the page's, counted
//! here once so the day sentence and `/fleet`'s `today` cannot disagree.
//!
//! **Retired classes.** The console counted `device.joined`/`device.left` channel boundaries and
//! `poll` rows; the hub writes neither (no channel boundary and no poller exist at the hub entry),
//! so the boundary classifier is gone. The `poll` bucket stays in [`DayBuckets`] because the day
//! wire shape and the shared `audit-buckets.json` table still name it (it is always zero on a hub
//! index that writes no poll row). The shared table's two boundary cases are the page's alone and
//! are skipped by this module's test with that reason recorded.

use std::collections::HashMap;

use serde_json::Value;

use super::AuditLog;

/// How many rows the calendar-day and range reads examine before they give up and say so.
///
/// The console's measured 50,000-line bound (more than a day and a night of the busiest fleet
/// observed) is the same bound here; the scan cost is stated when it is hit rather than served as
/// the whole day. The bound counts scanned lines, including the older row that proves a range's
/// cut: a range of exactly 50,000 in-range rows followed by an older retained row is therefore
/// `bounded` (the cut probe would be line 50,001), while 50,000 in-range rows that are the
/// oldest retained rows fit whole.
pub(crate) const DAY_SCAN_LIMIT: usize = 50_000;

/// What one calendar day holds, split by who can be proven to have made each row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DayBuckets {
    /// Rows a client made: `caller: "client"`, or a token with no caller.
    pub(crate) client_calls: u64,
    /// The client calls above whose exchange failed (status 400+, `ok: false`, or a JSON-RPC error).
    pub(crate) failed: u64,
    /// The hub's own reads: `caller: "console"` and not a failed poll.
    pub(crate) console: u64,
    /// The hub's own reads that failed.
    pub(crate) console_failed: u64,
    /// Failed polls: the console's retired bucket, always zero on the hub index (kept in the wire).
    pub(crate) poll: u64,
    /// The failed polls above.
    pub(crate) poll_failed: u64,
    /// Real rows with no caller and no token to prove a client made them.
    pub(crate) unattributed: u64,
    /// The unattributed rows that failed.
    pub(crate) unattributed_failed: u64,
}

/// One read of the audit for a local calendar day.
#[derive(Debug, Default)]
pub(crate) struct DayRead {
    /// The midnight this read cut at, in Unix milliseconds.
    pub(crate) day_start_ms: u64,
    /// The whole index's day, including rows that name no device (operator actions).
    pub(crate) all: DayBuckets,
    /// Each device's day. A device appears only when the day holds a row naming it.
    pub(crate) devices: HashMap<String, DayBuckets>,
    /// The local time the read's coverage starts at, when midnight is older than the record
    /// (retention pruning). `None` means the scan reached midnight and the day is whole.
    pub(crate) since_ms: Option<u64>,
    /// The scan hit [`DAY_SCAN_LIMIT`] before midnight: the counts are the newest rows only.
    /// The bound counts scanned lines, so an older retained row after exactly 50,000 in-day rows
    /// counts against it too.
    pub(crate) bounded: bool,
    /// Rows the scan examined; the read's cost, reported rather than guessed.
    pub(crate) lines_read: usize,
}

/// One read of the audit for a chosen time range, `[from_ms, to_ms)`.
#[derive(Debug, Default)]
pub(crate) struct RangeRead {
    /// The rows whose moment falls in `[from_ms, to_ms)`, newest first.
    pub(crate) lines: Vec<Value>,
    /// The moment the read's coverage starts at, when the record starts after `from_ms`.
    pub(crate) since_ms: Option<u64>,
    /// The scan hit [`DAY_SCAN_LIMIT`] before proving `from_ms` (an older row after exactly
    /// 50,000 in-range rows is the 50,001st scanned line): the answer is the newest rows only.
    pub(crate) bounded: bool,
    /// Rows the scan examined; the read's cost, reported rather than guessed.
    pub(crate) lines_read: usize,
}

impl AuditLog {
    /// The newest `limit` rows, newest first.
    pub(crate) fn newest(&self, limit: usize) -> Vec<Value> {
        self.store.newest(limit)
    }

    /// The file this audit reads, its size and the moments its rows span.
    pub(crate) fn source(&self) -> super::SourceFacts {
        self.store.source()
    }

    /// The newest `limit` rows that name `device`, newest first.
    ///
    /// The filter is applied during the read, not to [`AuditLog::newest`]'s window: another
    /// machine's newer traffic must not shorten this machine's day.
    pub(crate) fn newest_for(&self, device: &str, limit: usize) -> Vec<Value> {
        self.store.newest_matching(limit, |line| {
            line.get("device_id").and_then(Value::as_str) == Some(device)
        })
    }

    /// The rows whose moment falls in `[from_ms, to_ms)`, newest first.
    pub(crate) fn range(&self, from_ms: u64, to_ms: u64) -> RangeRead {
        self.range_with_limit(from_ms, to_ms, DAY_SCAN_LIMIT)
    }

    /// [`AuditLog::range`] with the line bound injected, so a test can observe the bound without
    /// writing 50,000 rows.
    pub(crate) fn range_with_limit(&self, from_ms: u64, to_ms: u64, limit: usize) -> RangeRead {
        let scan = self.store.newest_since(from_ms, limit);
        // A scan that ran out of record or hit its bound never saw a row older than `from_ms`, so
        // its oldest row is where the coverage starts.
        let since_ms = if scan.exhausted || scan.bounded {
            scan.oldest_ts_ms.filter(|oldest| *oldest > from_ms)
        } else {
            None
        };
        RangeRead {
            lines: scan
                .lines
                .into_iter()
                // `to_ms` is exclusive. A row with no moment cannot be proven inside any range.
                .filter(|line| {
                    line.get("ts_ms")
                        .and_then(Value::as_u64)
                        .is_some_and(|ts_ms| ts_ms < to_ms)
                })
                .collect(),
            since_ms,
            bounded: scan.bounded,
            lines_read: scan.lines_read,
        }
    }

    /// The local calendar day's counts, from a backwards scan that stops at local midnight.
    pub(crate) fn day(&self, now_ms: u64) -> DayRead {
        self.day_with_limit(now_ms, DAY_SCAN_LIMIT)
    }

    /// [`AuditLog::day`] with the line bound injected.
    pub(crate) fn day_with_limit(&self, now_ms: u64, limit: usize) -> DayRead {
        let midnight_ms = local_day_start_ms(now_ms);
        let scan = self.store.newest_since(midnight_ms, limit);
        let mut all = DayBuckets::default();
        let mut devices: HashMap<String, DayBuckets> = HashMap::new();
        // **THE DAY IS HALF-OPEN, `[midnight, now)`.** The scan stops at midnight and has no upper
        // bound; the upper end is exclusive so the count and every "today" filter keep one set.
        for line in scan
            .lines
            .iter()
            .filter(|line| line_in_window(line, midnight_ms, now_ms))
        {
            add_to_day(&mut all, line);
            if let Some(device) = line.get("device_id").and_then(Value::as_str) {
                add_to_day(devices.entry(device.to_owned()).or_default(), line);
            }
        }
        let since_ms = if scan.exhausted || scan.bounded {
            scan.oldest_ts_ms.filter(|oldest| *oldest > midnight_ms)
        } else {
            None
        };
        DayRead {
            day_start_ms: midnight_ms,
            all,
            devices,
            since_ms,
            bounded: scan.bounded,
            lines_read: scan.lines_read,
        }
    }
}

/// Whether a row's moment is in the half-open window `[from_ms, to_ms)`.
fn line_in_window(line: &Value, from_ms: u64, to_ms: u64) -> bool {
    line.get("ts_ms")
        .and_then(Value::as_u64)
        .is_some_and(|ts_ms| ts_ms >= from_ms && ts_ms < to_ms)
}

/// The hub host's local midnight at or before `now_ms`, in Unix milliseconds.
///
/// A DST transition can make a midnight nonexistent; `earliest` takes the first instant of the day
/// that exists rather than inventing one.
pub(crate) fn local_day_start_ms(now_ms: u64) -> u64 {
    use chrono::{Local, TimeZone};

    let Some(now) = Local.timestamp_millis_opt(now_ms as i64).single() else {
        return 0;
    };
    let Some(midnight) = now.date_naive().and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map(|midnight| midnight.timestamp_millis().max(0) as u64)
        .unwrap_or(0)
}

/// Whether a row is a client's call, by the same proof the page's header uses.
///
/// `caller: "client"` is the hub's own statement that an AI client made the call; a row with no
/// caller but a token is a client call from before the field existed; `caller: "console"` is never
/// one, even if a token were to appear on it. A failed poll is the console retrying itself and no
/// work; the hub writes no poll row, and the rule stays for the shared table.
pub(crate) fn is_client_call(line: &Value) -> bool {
    if line.get("kind").and_then(Value::as_str) == Some("poll") {
        return false;
    }
    match line.get("caller").and_then(Value::as_str) {
        Some("client") => true,
        Some("console") => false,
        _ => line.get("token_id").and_then(Value::as_str).is_some(),
    }
}

/// Whether the exchange failed, by the page's rule: status 400 or above, the live stream's
/// explicit `ok: false`, or a JSON-RPC error's detail on a stored row.
pub(crate) fn day_failed(line: &Value) -> bool {
    line.get("status")
        .and_then(Value::as_u64)
        .is_some_and(|status| status >= 400)
        || line.get("ok") == Some(&Value::Bool(false))
        || line
            .get("detail")
            .and_then(Value::as_str)
            .is_some_and(|detail| detail.starts_with("jsonrpc error"))
}

/// Add one audit row to one day's buckets, by the page's rule.
fn add_to_day(day: &mut DayBuckets, line: &Value) {
    let failed = day_failed(line);
    if line.get("kind").and_then(Value::as_str) == Some("poll") {
        day.poll += 1;
        day.poll_failed += u64::from(failed);
    } else if is_client_call(line) {
        day.client_calls += 1;
        day.failed += u64::from(failed);
    } else if line.get("caller").and_then(Value::as_str) == Some("console") {
        day.console += 1;
        day.console_failed += u64::from(failed);
    } else {
        day.unattributed += 1;
        day.unattributed_failed += u64::from(failed);
    }
}

#[cfg(test)]
pub(crate) fn is_console_read(line: &Value) -> bool {
    line.get("kind").and_then(Value::as_str) != Some("poll")
        && line.get("caller").and_then(Value::as_str) == Some("console")
}
