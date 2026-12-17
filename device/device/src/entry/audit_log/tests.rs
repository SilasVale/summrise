//! The hub audit index's tests: append/read/retention/follow, the control and MCP adapters, the
//! window/day readouts, the shared bucketing table and the stored-sentence templates.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use summrise_control::audit::{Caller as ControlCaller, ControlAudit, Entry as ControlEntry};

use super::record::{Caller, Entry};
use super::sentence::line_sentence;
use super::window::{
    day_failed, is_client_call, is_console_read, local_day_start_ms, DayBuckets, DAY_SCAN_LIMIT,
};
use super::{AuditLog, McpCallAudit, AUDIT_MAX_BYTES};
use crate::entry::mcp::audit::{Caller as McpCaller, McpAuditRow, McpAuditSink};

/// A directory this test owns, removed with it.
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "summrise-hub-audit-{}-{label}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the test directory is creatable");
        TempDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const NOW: u64 = 1_700_000_000_000;

fn clock(now: u64) -> Arc<dyn Fn() -> u64 + Send + Sync> {
    Arc::new(move || now)
}

fn open(dir: &TempDir) -> AuditLog {
    AuditLog::open(dir.path(), clock(NOW)).expect("the hub audit index opens")
}

/// One stored audit row with the minimal required fields.
fn entry<'a>(kind: &'static str, status: u16) -> Entry<'a> {
    Entry {
        ts_ms: NOW,
        kind,
        device_id: None,
        status,
        detail: None,
        tool: None,
        txn: None,
        token_id: None,
        caller: None,
        machine_seq: None,
        trace: None,
        actor: None,
    }
}

fn append(audit: &AuditLog, value: &Entry<'_>) {
    assert!(audit.append(value), "the row is appended");
}

#[test]
fn rows_persist_across_reopen_and_read_newest_first() {
    let dir = TempDir::new("reopen");
    {
        let audit = open(&dir);
        for (kind, ts) in [("enroll", 10u64), ("grant", 20), ("token", 30)] {
            let mut row = entry(kind, 200);
            row.ts_ms = ts;
            append(&audit, &row);
        }
        let newest = audit.newest(2);
        assert_eq!(newest.len(), 2);
        assert_eq!(newest[0]["kind"], "token");
        assert_eq!(newest[1]["kind"], "grant");
        assert_eq!(audit.newest(0).len(), 0, "limit 0 reads nothing");
    }
    // A second open reads the same record from disk (one record, no rotation).
    let audit = open(&dir);
    let all = audit.newest(10);
    assert_eq!(all.len(), 3, "{all:?}");
    assert_eq!(all[0]["kind"], "token", "newest first after reopen");
    assert_eq!(all[2]["kind"], "enroll");
    assert!(dir.path().join("audit.db").exists());
}

#[test]
fn retention_prunes_the_oldest_rows_under_the_byte_budget() {
    let dir = TempDir::new("retention");
    // A tiny budget: each row is ~90 bytes, so a few hundred bytes retain only the newest handful.
    let audit = AuditLog::open_with_limit(dir.path(), 700, clock(NOW)).expect("the index opens");
    for index in 0..40u64 {
        let mut row = entry("mcp", 200);
        row.ts_ms = 1_000 + index;
        row.tool = Some("runs.exec");
        row.trace = Some("0123456789abcdef0123456789abcdef");
        append(&audit, &row);
    }
    let retained = audit.newest(1_000);
    assert!(!retained.is_empty(), "some rows survive the budget");
    assert!(
        retained.len() < 40,
        "retention pruned the oldest rows: {} retained",
        retained.len()
    );
    let newest_ts = retained[0]["ts_ms"].as_u64().expect("a moment");
    assert_eq!(newest_ts, 1_039, "the newest row is kept");
    let oldest_ts = retained.last().and_then(|row| row["ts_ms"].as_u64());
    assert!(
        oldest_ts.is_some_and(|ts| ts > 1_000),
        "the oldest rows were the ones pruned: {oldest_ts:?}"
    );
    // Newest-first, strictly descending, no duplicates or torn rows.
    let mut previous = u64::MAX;
    for row in &retained {
        let ts = row["ts_ms"].as_u64().expect("a moment");
        assert!(
            ts < previous,
            "strictly newest-first: {ts} after {previous}"
        );
        previous = ts;
        assert_eq!(row["kind"], "mcp");
    }
}

#[test]
fn follow_publishes_each_row_with_its_sentence() {
    let dir = TempDir::new("follow");
    let audit = open(&dir);
    let mut first = audit.follow();
    let mut second = audit.follow();
    let mut row = entry("mcp", 200);
    row.tool = Some("journal.read");
    row.trace = Some("0123456789abcdef0123456789abcdef");
    append(&audit, &row);
    for receiver in [&mut first, &mut second] {
        let received = receiver.try_recv().expect("the row is broadcast");
        assert_eq!(received["kind"], "mcp");
        assert_eq!(received["tool"], "journal.read");
        assert_eq!(
            received["sentence"], "Read the machine's record",
            "the live row carries its derived sentence: {received}"
        );
        assert!(
            received.get("ms").is_none(),
            "no latency is invented here (R10): {received}"
        );
    }
    assert!(first.try_recv().is_err(), "one append sends one row");
    // A failed mcp row's sentence is the failure template.
    let mut failed = entry("mcp", 502);
    failed.tool = Some("terminal.write");
    append(&audit, &failed);
    let received = first.try_recv().expect("the failed row is broadcast");
    assert_eq!(received["sentence"], "`terminal.write` failed");
}

#[test]
fn concurrent_appends_are_serialized_without_loss_or_duplicates() {
    let dir = TempDir::new("concurrent");
    let audit = Arc::new(open(&dir));
    std::thread::scope(|scope| {
        for worker in 0..8u64 {
            let audit = Arc::clone(&audit);
            scope.spawn(move || {
                for index in 0..20u64 {
                    let mut row = entry("mcp", 200);
                    row.ts_ms = 1_000 + worker * 100 + index;
                    row.tool = Some("host.facts");
                    row.trace = Some("0123456789abcdef0123456789abcdef");
                    assert!(audit.append(&row));
                }
            });
        }
    });
    let rows = audit.newest(1_000);
    assert_eq!(rows.len(), 160, "every row was written exactly once");
    let mut moments: Vec<u64> = rows
        .iter()
        .map(|row| row["ts_ms"].as_u64().expect("a moment"))
        .collect();
    moments.sort_unstable();
    moments.dedup();
    assert_eq!(moments.len(), 160, "no row was duplicated or lost");
    let all_valid = rows
        .iter()
        .all(|row| row["kind"] == "mcp" && row["tool"] == "host.facts" && row["ts_ms"].is_u64());
    assert!(all_valid, "no row was torn: {rows:?}");
}

#[test]
fn source_reports_the_one_record_budget_and_span() {
    let dir = TempDir::new("source");
    let audit = open(&dir);
    let empty = audit.source();
    assert_eq!(empty.file.as_deref(), Some("audit.db"));
    assert_eq!(empty.max_bytes, AUDIT_MAX_BYTES);
    assert_eq!(empty.max_bytes, 8 * 1024 * 1024);
    assert_eq!(empty.rotations, 0);
    assert!(empty.oldest_ts_ms.is_none() && empty.newest_ts_ms.is_none());

    for ts in [10u64, 20, 30] {
        let mut row = entry("grant", 200);
        row.ts_ms = ts;
        append(&audit, &row);
    }
    let facts = audit.source();
    assert_eq!(facts.file.as_deref(), Some("audit.db"));
    assert_eq!(facts.oldest_ts_ms, Some(10));
    assert_eq!(facts.newest_ts_ms, Some(30));
    assert!(
        facts.bytes.is_some_and(|bytes| bytes > 0),
        "the stored size is stated: {facts:?}"
    );
    let wire = serde_json::to_value(&facts).expect("source facts serialize");
    assert_eq!(wire["file"], "audit.db");
    assert_eq!(wire["rotations"], 0);
    assert_eq!(wire["max_bytes"], 8 * 1024 * 1024);
    assert!(
        wire.get("rotated").is_none(),
        "the retired rotation field is never emitted: {wire}"
    );
}

#[test]
fn the_control_adapter_stores_control_rows_row_for_row() {
    let dir = TempDir::new("control-adapter");
    let audit = open(&dir);
    let device_id = "ab".repeat(32);
    let row = ControlEntry {
        ts_ms: 123,
        kind: "grant",
        device_id: Some(device_id.as_str()),
        status: 200,
        detail: Some("issued"),
        tool: Some("files.read"),
        txn: Some("txn-1"),
        token_id: Some("tok-1"),
        caller: Some(ControlCaller::Client),
        machine_seq: Some(9),
        trace: Some("0123456789abcdef0123456789abcdef"),
        actor: Some("session"),
    };
    futures_lite_block(ControlAudit::append(&audit, &row));
    let rows = audit.newest(10);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let stored = &rows[0];
    assert_eq!(stored["ts_ms"], 123);
    assert_eq!(stored["kind"], "grant");
    assert_eq!(stored["device_id"], device_id);
    assert_eq!(stored["status"], 200);
    assert_eq!(stored["detail"], "issued");
    assert_eq!(stored["tool"], "files.read");
    assert_eq!(stored["txn"], "txn-1");
    assert_eq!(stored["token_id"], "tok-1");
    assert_eq!(stored["caller"], "client");
    assert_eq!(stored["machine_seq"], 9);
    assert_eq!(stored["trace"], "0123456789abcdef0123456789abcdef");
    assert_eq!(stored["actor"], "session");
}

#[test]
fn the_mcp_adapter_maps_the_door_row_and_uses_the_hub_clock() {
    let dir = TempDir::new("mcp-adapter");
    let audit = Arc::new(open(&dir));
    let sink = McpCallAudit::new(Arc::clone(&audit));
    sink.record(McpAuditRow {
        kind: "mcp",
        device_id: Some("cd".repeat(32).as_str()),
        status: 200,
        detail: None,
        tool: Some("journal.read"),
        token_id: Some("tok-9"),
        caller: Some(McpCaller::Client),
        actor: None,
        trace: "0123456789abcdef0123456789abcdef",
        txn: None,
        machine_seq: None,
    });
    // An operator page's own `/mcp` call says `caller: console` and carries no token id.
    sink.record(McpAuditRow {
        kind: "mcp",
        device_id: Some("cd".repeat(32).as_str()),
        status: 200,
        detail: None,
        tool: Some("host.facts"),
        token_id: None,
        caller: Some(McpCaller::Console),
        actor: None,
        trace: "fedcba9876543210fedcba9876543210",
        txn: None,
        machine_seq: None,
    });
    // A pre-control denial has no device, no caller and one closed detail.
    sink.record(McpAuditRow {
        kind: "denied",
        device_id: None,
        status: 401,
        detail: Some("unauthorized"),
        tool: None,
        token_id: None,
        caller: None,
        actor: None,
        trace: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        txn: None,
        machine_seq: None,
    });
    let rows = audit.newest(10);
    assert_eq!(rows.len(), 3, "{rows:?}");
    let denied = rows
        .iter()
        .find(|row| row["kind"] == "denied")
        .expect("denied row");
    assert_eq!(denied["status"], 401);
    assert_eq!(denied["detail"], "unauthorized");
    for key in [
        "device_id",
        "tool",
        "token_id",
        "caller",
        "txn",
        "machine_seq",
        "actor",
    ] {
        assert!(
            denied.get(key).is_none(),
            "an absent fact is omitted, never null: {key} in {denied}"
        );
    }
    let client = rows
        .iter()
        .find(|row| row["token_id"] == "tok-9")
        .expect("client row");
    assert_eq!(client["ts_ms"], NOW, "the hub clock dates the row");
    assert_eq!(client["caller"], "client");
    assert_eq!(client["tool"], "journal.read");
    assert_eq!(client["trace"], "0123456789abcdef0123456789abcdef");
    let console = rows
        .iter()
        .find(|row| row["caller"] == "console")
        .expect("console row");
    assert_eq!(console["tool"], "host.facts");
    assert_eq!(console["caller"], "console");
    assert!(console.get("token_id").is_none());
    assert!(
        console.get("sentence").is_none(),
        "the stored row has no sentence; the read path adds it"
    );
    assert_eq!(
        super::sentence::line_sentence(console),
        "Read the machine's facts",
        "the generic stored-row sentence names the tool, never its raw name"
    );
}

#[test]
fn an_entry_carries_no_payload_or_secret_field() {
    let dir = TempDir::new("no-secret");
    let audit = open(&dir);
    let mut row = entry("mcp", 200);
    row.tool = Some("files.write");
    row.token_id = Some("token-record-id");
    row.trace = Some("0123456789abcdef0123456789abcdef");
    row.detail = Some("workspace_policy_denied");
    append(&audit, &row);
    let stored = &audit.newest(1)[0];
    let keys: Vec<&str> = stored
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    // A stored row carries only the required facts; `sentence` is a read-time field the handlers
    // and the live broadcast add (the console's own stored shape has no `sentence` either).
    let mut expected = vec!["ts_ms", "kind", "status"];
    expected.sort_unstable();
    assert!(
        stored.get("sentence").is_none(),
        "the stored row carries no sentence: {stored}"
    );
    let mut actual: Vec<&str> = keys
        .iter()
        .copied()
        .filter(|key| {
            ![
                "device_id",
                "detail",
                "tool",
                "txn",
                "token_id",
                "caller",
                "machine_seq",
                "trace",
                "actor",
            ]
            .contains(key)
        })
        .collect();
    actual.sort_unstable();
    assert_eq!(
        actual, expected,
        "the required keys are exactly these: {keys:?}"
    );
    for forbidden in [
        "body",
        "args",
        "arguments",
        "secret",
        "credential",
        "assertion",
        "cookie",
    ] {
        assert!(
            stored.get(forbidden).is_none(),
            "an audit row never carries {forbidden}: {stored}"
        );
    }
}

#[test]
fn newest_for_filters_during_the_scan() {
    let dir = TempDir::new("newest-for");
    let audit = open(&dir);
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    for (device, ts) in [
        (a.as_str(), 10u64),
        (a.as_str(), 20),
        (b.as_str(), 30),
        (b.as_str(), 40),
    ] {
        let mut row = entry("mcp", 200);
        row.ts_ms = ts;
        row.device_id = Some(device);
        append(&audit, &row);
    }
    let rows = audit.newest_for(&a, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0]["ts_ms"], 20,
        "another device's newer rows do not push it out: {rows:?}"
    );
    let newest = audit.newest(2);
    assert_eq!(newest[0]["ts_ms"], 40);
}

#[test]
fn the_day_reads_the_local_calendar_day_half_open_and_buckets_by_the_page_rule() {
    let dir = TempDir::new("day");
    let audit = open(&dir);
    let now = NOW;
    let midnight = local_day_start_ms(now);
    assert!(
        midnight > 0 && midnight < now,
        "midnight={midnight} now={now}"
    );
    let device = "ab".repeat(32);
    // Append oldest to newest: the scan runs newest-first by record sequence, so the one row
    // before midnight must be the record's first row for the scan to stop on it.
    let rows = [
        // A row before midnight is outside the day, and ends the backwards scan.
        json!({ "ts_ms": midnight - 1, "kind": "mcp", "device_id": device, "status": 200, "caller": "client" }),
        // A client call through a token: client, failed (status 500).
        json!({ "ts_ms": midnight, "kind": "mcp", "device_id": device, "status": 500, "caller": "client" }),
        // A client call whose caller is absent but a token proves it: client, ok.
        json!({ "ts_ms": midnight + 1, "kind": "mcp", "device_id": device, "status": 200, "token_id": "tok-1" }),
        // An operator action with no caller: unattributed, ok.
        json!({ "ts_ms": now - 3, "kind": "grant", "status": 200 }),
        // A failed console read: console_failed.
        json!({ "ts_ms": now - 2, "kind": "mcp", "device_id": device, "status": 502, "caller": "console" }),
        // The hub's own read: console, ok.
        json!({ "ts_ms": now - 1, "kind": "mcp", "device_id": device, "status": 200, "caller": "console" }),
        // A row exactly at `now` is outside the half-open day.
        json!({ "ts_ms": now, "kind": "mcp", "device_id": device, "status": 200, "caller": "client" }),
    ];
    for row in &rows {
        assert!(audit.store.append(row), "the row seeds");
    }
    let day = audit.day(now);
    assert_eq!(day.day_start_ms, midnight);
    assert_eq!(
        day.all,
        DayBuckets {
            client_calls: 2,
            failed: 1,
            console: 2,
            console_failed: 1,
            poll: 0,
            poll_failed: 0,
            unattributed: 1,
            unattributed_failed: 0,
        },
        "the day's buckets: {day:?}"
    );
    assert_eq!(
        day.devices.len(),
        1,
        "only one device named: {:?}",
        day.devices.keys()
    );
    let device_day = day.devices.get(&device).expect("the device's day");
    assert_eq!(device_day.client_calls, 2);
    assert_eq!(device_day.console, 2);
    assert_eq!(device_day.unattributed, 0, "the grant row names no device");
    assert_eq!(
        day.lines_read, 7,
        "every scanned row was counted, including the outside ones"
    );
    assert!(!day.bounded);
    // The scan reached the record's first retained row at `midnight - 1` (older than the cut), so
    // coverage starts before midnight and the day is whole.
    assert_eq!(day.since_ms, None);

    let limited = audit.day_with_limit(now, 2);
    assert!(limited.bounded, "the injected bound was hit");
    assert_eq!(limited.lines_read, 2);
    assert_eq!(limited.all.console, 1, "only the newest rows were counted");
    assert_eq!(limited.all.client_calls, 0);
    assert_eq!(limited.since_ms, Some(now - 1), "the bound's cut is stated");
}

#[test]
fn day_since_is_stated_when_the_record_starts_after_midnight() {
    let dir = TempDir::new("day-since");
    let audit = open(&dir);
    let now = NOW;
    let midnight = local_day_start_ms(now);
    for ts in [midnight + 1_000, midnight + 2_000] {
        let mut row = entry("mcp", 200);
        row.ts_ms = ts;
        row.caller = Some(Caller::Client);
        append(&audit, &row);
    }
    let day = audit.day(now);
    assert_eq!(day.all.client_calls, 2);
    assert_eq!(day.lines_read, 2);
    assert!(!day.bounded);
    assert_eq!(
        day.since_ms,
        Some(midnight + 1_000),
        "the record starts after midnight: {day:?}"
    );
    // A row exactly at midnight proves the whole day: there is no earlier today row it missed.
    let dir = TempDir::new("day-midnight");
    let audit = open(&dir);
    let mut row = entry("mcp", 200);
    row.ts_ms = midnight;
    row.caller = Some(Caller::Client);
    append(&audit, &row);
    let day = audit.day(now);
    assert_eq!(day.all.client_calls, 1);
    assert_eq!(day.since_ms, None, "a row at midnight covers the whole day");
}

#[test]
fn range_is_half_open_and_states_since_and_bounded() {
    let dir = TempDir::new("range");
    let audit = open(&dir);
    for ts in [10u64, 20, 30] {
        let mut row = entry("mcp", 200);
        row.ts_ms = ts;
        append(&audit, &row);
    }
    // `< to_ms` is exclusive and `>= from_ms` inclusive.
    let read = audit.range(20, 30);
    assert_eq!(
        read.lines
            .iter()
            .map(|row| row["ts_ms"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![20],
        "the row at `to` is not in the range: {:?}",
        read.lines
    );
    assert_eq!(
        read.lines_read, 3,
        "the scan examined 30, 20 and stopped at 10"
    );
    assert!(!read.bounded);
    assert_eq!(read.since_ms, None);

    // A range that starts before the record: the scan exhausted and its oldest row is > from.
    let read = audit.range(5, 40);
    assert_eq!(read.lines.len(), 3);
    assert_eq!(
        read.lines
            .iter()
            .map(|row| row["ts_ms"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![30, 20, 10],
        "newest first"
    );
    assert_eq!(
        read.since_ms,
        Some(10),
        "coverage starts at the oldest retained row"
    );
    assert!(!read.bounded);

    // A range that starts exactly at the oldest row is whole: coverage starts at `from`.
    let read = audit.range(10, 40);
    assert_eq!(read.since_ms, None);

    // The injected bound cuts the scan and says so.
    let read = audit.range_with_limit(5, 40, 2);
    assert!(read.bounded);
    assert_eq!(read.lines.len(), 2);
    assert_eq!(read.lines_read, 2);
    assert_eq!(read.since_ms, Some(20), "the cut is where coverage starts");
}

/// **THE 50,000-LINE SCAN BOUND COUNTS SCANNED LINES, INCLUDING THE OLDER ROW THAT PROVES A
/// RANGE'S LOWER EDGE.** Exactly 50,000 in-range rows that are the oldest retained rows fit the
/// bound whole; once any older retained row sits below them, proving the cut needs a 50,001st
/// scanned line, so the read reports `bounded` instead of answering a range it cannot prove.
#[test]
fn the_scan_bound_admits_exactly_fifty_thousand_in_range_rows_and_counts_the_cut_probe() {
    let dir = TempDir::new("range-boundary");
    let audit = open(&dir);
    let from = 1_000_000u64;
    let to = from + 60_000;
    let values: Vec<Value> = (0..DAY_SCAN_LIMIT as u64)
        .map(|index| json!({ "ts_ms": from + index, "kind": "grant", "status": 200 }))
        .collect();
    assert!(
        audit.append_many_for_test(&values),
        "50,000 in-range rows seed in one transaction"
    );
    let read = audit.range(from, to);
    assert!(
        !read.bounded,
        "50,000 in-range rows fit the bound when they are the oldest retained rows"
    );
    assert_eq!(read.lines.len(), DAY_SCAN_LIMIT);
    assert_eq!(read.lines_read, DAY_SCAN_LIMIT);
    assert_eq!(
        read.since_ms, None,
        "the oldest collected row is exactly `from`: coverage starts at the range start"
    );
    assert_eq!(
        read.lines.last().and_then(|row| row["ts_ms"].as_u64()),
        Some(from),
        "the oldest in-range row is the last collected line"
    );

    // One older retained row below them (seeded first, so it is older in the append-ordered log):
    // the scan must reach a 50,001st line to prove the cut, which the 50,000-line bound does not
    // cover. The read reports bounded and never silently serves the partial range as whole.
    let cut_dir = TempDir::new("range-boundary-cut");
    let cut = open(&cut_dir);
    assert!(
        cut.append_many_for_test(&[json!({ "ts_ms": from - 1, "kind": "grant", "status": 200 })]),
        "the older row beneath the range seeds"
    );
    assert!(
        cut.append_many_for_test(&values),
        "50,000 in-range rows seed above the older row in one transaction"
    );
    let read = cut.range(from, to);
    assert!(
        read.bounded,
        "exactly 50,000 in-range rows plus any older retained row is over the scan bound"
    );
    assert_eq!(read.lines.len(), DAY_SCAN_LIMIT);
    assert_eq!(
        read.lines_read, DAY_SCAN_LIMIT,
        "the bound stopped the scan before the older cut probe was counted"
    );
    assert_eq!(
        read.since_ms, None,
        "the oldest collected row is `from`; the older row is outside the range"
    );
}

#[test]
fn local_midnight_is_the_local_day_start() {
    use chrono::{Datelike, Local, TimeZone};
    let now = NOW;
    let midnight = local_day_start_ms(now);
    let now_local = Local
        .timestamp_millis_opt(now as i64)
        .single()
        .expect("a local moment");
    let midnight_local = Local
        .timestamp_millis_opt(midnight as i64)
        .single()
        .expect("a local midnight");
    assert_eq!(midnight_local.date_naive(), now_local.date_naive());
    assert_eq!(
        midnight_local.time(),
        chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap()
    );
    assert_eq!(midnight_local.year(), now_local.year());
    assert_eq!(midnight_local.month(), now_local.month());
    assert_eq!(midnight_local.day(), now_local.day());
    assert!(midnight <= now);
}

/// The shared table, read from the repo's specs — the same file the page's test reads.
fn shared_table() -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/contracts/audit-buckets.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|cause| panic!("the shared table at {}: {cause}", path.display()));
    serde_json::from_str(&text).expect("the shared table is JSON")
}

fn is_poll(line: &Value) -> bool {
    line.get("kind").and_then(Value::as_str) == Some("poll")
}

/// The shared table's `boundary` cases are the retired channel-boundary class (`device.joined` /
/// `device.left`): the hub writes no device row (R1), so the table's boundary cases are the page's
/// alone. Every other case must agree exactly.
fn retired_boundary_case(case: &Value) -> bool {
    case["boundary"].as_bool().unwrap_or(false)
}

#[test]
fn the_bucketing_rule_is_the_shared_table() {
    let table = shared_table();
    let cases = table["cases"].as_array().expect("the table holds cases");
    assert!(!cases.is_empty(), "a table with no cases proves nothing");
    let mut skipped = 0usize;
    for case in cases {
        let why = case["why"].as_str().unwrap_or("(no reason given)");
        let line = &case["line"];
        if retired_boundary_case(case) {
            // The retired class: the line is a channel boundary and the hub writes none. Only
            // assert that it is exactly that retired shape, so a new table case is never silently
            // skipped.
            assert_eq!(
                line["kind"], "device",
                "the only skipped cases are the retired channel boundaries: {why}"
            );
            skipped += 1;
            continue;
        }
        assert_eq!(
            is_poll(line),
            case["poll"].as_bool().unwrap(),
            "{why}: poll"
        );
        assert_eq!(
            is_client_call(line),
            case["client"].as_bool().unwrap(),
            "{why}: client"
        );
        assert_eq!(
            is_console_read(line),
            case["console"].as_bool().unwrap(),
            "{why}: console"
        );
    }
    assert_eq!(
        skipped, 2,
        "the shared table's two boundary cases are the retired class"
    );
}

#[test]
fn every_case_but_a_boundary_lands_in_at_most_one_bucket() {
    let table = shared_table();
    let cases = table["cases"].as_array().expect("cases");
    let mut unattributed = 0;
    for case in cases {
        if retired_boundary_case(case) {
            continue;
        }
        let line = &case["line"];
        let count = usize::from(is_poll(line))
            + usize::from(is_client_call(line))
            + usize::from(is_console_read(line));
        assert!(
            count <= 1,
            "a row is in at most one bucket: {}",
            case["why"]
        );
        if count == 0 {
            unattributed += 1;
        }
    }
    assert!(
        unattributed > 0,
        "the table must hold a case that lands in no bucket, or the fourth one is untested"
    );
}

#[test]
fn failure_is_proven_by_status_ok_or_jsonrpc_detail() {
    assert!(day_failed(&json!({ "status": 400 })));
    assert!(day_failed(&json!({ "status": 502 })));
    assert!(day_failed(&json!({ "status": 200, "ok": false })));
    assert!(day_failed(
        &json!({ "status": 200, "detail": "jsonrpc error -32001" })
    ));
    assert!(!day_failed(&json!({ "status": 200 })));
    assert!(!day_failed(&json!({ "status": 200, "ok": true })));
    // A 424 is a tool-level failure the hub stored as a refusal; the optional `ok` never clears
    // a failing status (the shared table names the same case).
    assert!(day_failed(
        &json!({ "status": 424, "detail": "device_error", "ok": true })
    ));
    // A 200 with a non-jsonrpc detail stays a success: the rule reads the two failure proofs.
    assert!(!day_failed(
        &json!({ "status": 200, "detail": "device_error", "ok": true })
    ));
    assert!(!day_failed(&json!({})));
}

#[test]
fn sentence_templates_cover_every_registry_tool() {
    let missing: Vec<&str> = summrise_core::registry::CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools)
        .filter(|tool| {
            super::sentence::tool_sentence_or_fallback(tool.name) == format!("Used `{}`", tool.name)
        })
        .map(|tool| tool.name)
        .collect();
    assert!(
        missing.is_empty(),
        "these tools are declared by the registry but the sentence table has no sentence for them: {missing:?}"
    );
}

#[test]
fn the_sentence_table_names_only_declared_tools() {
    let source = super::sentence::sentence_table_source();
    let start = source
        .find("fn tool_sentence(tool: &str)")
        .expect("tool_sentence is in sentence.rs");
    let rest = &source[start..];
    let end = rest
        .find("pub(crate) fn line_sentence")
        .expect("line_sentence follows tool_sentence");
    let table = &rest[..end];
    let mut names = Vec::new();
    let mut rest = table;
    while let Some(open) = rest.find('"') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('"') else { break };
        let literal = &after[..close];
        let namespaced = (literal.contains('.') || literal.contains('/'))
            && literal.chars().all(|character| {
                character.is_ascii_lowercase()
                    || character.is_ascii_digit()
                    || character == '_'
                    || character == '.'
                    || character == '/'
            });
        if namespaced {
            names.push(literal);
        }
        rest = &after[close + 1..];
    }
    names.sort_unstable();
    names.dedup();
    let extra: Vec<&str> = names
        .iter()
        .copied()
        .filter(|name| summrise_core::registry::tool(name).is_none())
        .collect();
    assert!(
        extra.is_empty(),
        "the sentence table names tools the registry does not declare: {extra:?}"
    );
}

#[test]
fn stored_lines_get_generic_sentences_never_a_raw_tool_name() {
    assert_eq!(
        line_sentence(&json!({ "kind": "mcp", "tool": "runs.exec", "status": 200 })),
        "Ran a command"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "mcp", "tool": "host.facts", "status": 200 })),
        "Read the machine's facts"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "mcp", "tool": "journal.read", "status": 200 })),
        "Read the machine's record"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "mcp", "tool": "runs.exec", "status": 500 })),
        "`runs.exec` failed"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "mcp", "tool": "plugins.install", "status": 200 })),
        "Used `plugins.install`",
        "an unknown tool is named, not invented"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "mcp", "status": 502 })),
        "A tools request failed"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "mcp", "status": 200 })),
        "Listed the machine's tools"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "grant", "status": 200 })),
        "Issued a grant"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "token", "status": 200 })),
        "Issued a client token"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "token_revoke", "status": 200 })),
        "Revoked a client token"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "register", "status": 200 })),
        "A machine registered"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "enroll", "status": 200 })),
        "Created an enrollment code"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "denied", "tool": "terminal.write", "status": 403 })),
        "Refused `terminal.write`"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "denied", "status": 401 })),
        "Refused a request"
    );
    assert_eq!(
        line_sentence(&json!({ "kind": "auth", "status": 200 })),
        "An operator action"
    );
}

#[test]
fn a_fresh_index_reads_empty_and_states_the_whole_day() {
    let dir = TempDir::new("fresh");
    let audit = open(&dir);
    assert!(audit.newest(100).is_empty());
    assert!(audit.newest_for(&"ab".repeat(32), 100).is_empty());
    let now = NOW;
    let day = audit.day(now);
    assert_eq!(day.all, DayBuckets::default());
    assert!(day.devices.is_empty());
    assert!(!day.bounded);
    assert_eq!(day.lines_read, 0);
    assert_eq!(day.since_ms, None, "an empty record proves an empty day");
    let read = audit.range(0, now);
    assert!(read.lines.is_empty());
    assert!(!read.bounded);
    assert_eq!(read.lines_read, 0);
    assert_eq!(read.since_ms, None);
    assert_eq!(DAY_SCAN_LIMIT, 50_000);
}

fn futures_lite_block<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, Waker};
    let waker = Waker::noop();
    let mut context = Context::from_waker(waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}
