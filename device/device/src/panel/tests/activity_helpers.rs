use super::*;

#[test]
fn a_tool_end_row_joins_its_call_instead_of_printing_end() {
    let html = page(&facts(), None, "test-boot").into_string();

    assert!(html.contains("terminal.create"));
    assert!(
        html.contains(r#"<span class="kind"> ok</span>"#),
        "the outcome is the call's own row: {html}"
    );
    assert!(!html.contains(">end<"), "the raw end row is not printed");
}

/// Local noon on a fixed day, in whatever timezone the test host has. The panel groups by the
/// same local calendar, so the fixture's days stay the days under any `TZ`.
pub(crate) fn local_noon(year: i32, month: u32, day: u32) -> u64 {
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day).expect("a real day");
    let noon = date.and_hms_opt(12, 0, 0).expect("a real time");
    Local
        .from_local_datetime(&noon)
        .earliest()
        .expect("noon exists on this host")
        .timestamp_millis() as u64
}

pub(crate) fn begin(id: u64, at: u64, tool: &str, transport: &str) -> serde_json::Value {
    json!({
        "id": id,
        "ts_ms": at,
        "event": "begin",
        "tool": tool,
        "decision": "allow",
        "transport": transport
    })
}

pub(crate) fn end(
    id: u64,
    at: u64,
    ok: bool,
    error_kind: Option<&str>,
    transport: &str,
) -> serde_json::Value {
    json!({
        "id": id,
        "ts_ms": at,
        "event": "end",
        "ok": ok,
        "error_kind": error_kind,
        "transport": transport
    })
}

/// `count` calls on one local day, newest first, one `begin`/`end` pair each.
pub(crate) fn calls_on_one_day(count: usize, noon: u64) -> Vec<serde_json::Value> {
    let mut audit = Vec::with_capacity(count * 2);
    for index in 0..count as u64 {
        let at = noon + index * 60_000;
        audit.push(begin(index + 1, at, &format!("tool-{index:02}"), "console"));
        audit.push(end(index + 1, at + 1_000, true, None, "console"));
    }
    audit
}
