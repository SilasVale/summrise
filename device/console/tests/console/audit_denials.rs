//! the audit and denial logs and their exports.

use crate::common::{
    audit_lines, denial_lines, get, post_json, register_fixture_device, seed_audit_file, send,
    send_bytes, signing_key, Fixture, START_MS,
};
use axum::http::header;
use axum::http::StatusCode;
use serde_json::json;
use serde_json::Value;

#[tokio::test]
async fn the_audit_route_requires_an_operator_session() {
    let fixture = Fixture::new("audit-no-session");

    let (status, body) = send(fixture.app(), get("/audit", None)).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

#[tokio::test]
async fn the_audit_lists_the_newest_lines_first() {
    let fixture = Fixture::new("audit-newest-first");
    let session = fixture.authenticate().await;
    fixture.enroll(&session).await;
    let device_id = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    fixture.create_grant(&session, &device_id, 60).await;

    let (status, body) = send(fixture.app(), get("/audit?limit=2", Some(&session))).await;

    assert_eq!(status, StatusCode::OK);
    let newest = body.as_array().expect("a list of audit lines");
    assert_eq!(newest.len(), 2);
    assert_eq!(newest[0]["kind"], json!("grant"));
    assert_eq!(newest[1]["kind"], json!("register"));
    assert_eq!(newest[0]["status"], json!(200));
    assert_eq!(newest[0]["ts_ms"], json!(START_MS));

    let (_, all) = send(fixture.app(), get("/audit", Some(&session))).await;
    let kinds: Vec<Value> = all
        .as_array()
        .expect("a list")
        .iter()
        .map(|line| line["kind"].clone())
        .collect();
    assert_eq!(
        kinds,
        vec![
            json!("grant"),
            json!("register"),
            json!("enroll"),
            json!("auth"),
            json!("enroll"),
            json!("auth")
        ],
        "one line per operator action, newest first, sign-ins included"
    );
}

/// The audit window can be one machine's: a device filter is applied during the read, so another
/// machine's newer traffic cannot push this machine's lines out of the returned window.
#[tokio::test]
async fn the_audit_window_can_be_one_machines() {
    let fixture = Fixture::new("audit-one-machine");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let beta = "b2".repeat(32);

    // Alpha's six lines are the older generation; beta has written eight newer ones. A fleet read
    // capped at three stops inside beta's traffic, so a filter applied *after* the cap would return
    // nothing for alpha — exactly the bug the device read has to avoid.
    let alpha_lines: Vec<Value> = (0..6)
        .map(|index| {
            json!({
                "ts_ms": START_MS + index,
                "kind": "mcp",
                "device_id": alpha.as_str(),
                "status": 200,
                "tool": "terminal.list",
            })
        })
        .collect();
    let beta_lines: Vec<Value> = (0..8)
        .map(|index| {
            json!({
                "ts_ms": START_MS + 100 + index,
                "kind": "mcp",
                "device_id": beta.as_str(),
                "status": 200,
                "tool": "files.read",
            })
        })
        .collect();
    seed_audit_file(&fixture, "audit.1.jsonl", &alpha_lines);
    seed_audit_file(&fixture, "audit.jsonl", &beta_lines);

    // Without `device` the answer is the fleet's newest three, unchanged: beta's.
    let (status, body) = send(fixture.app(), get("/audit?limit=3", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    let fleet = body.as_array().expect("a list of audit lines");
    assert_eq!(fleet.len(), 3);
    assert!(
        fleet.iter().all(|line| line["device_id"] == json!(beta)),
        "{fleet:?}"
    );

    // With `device`, alpha gets three of its own lines even though eight newer beta lines exist, and
    // they come newest first from the rotated generation.
    let (status, body) = send(
        fixture.app(),
        get(&format!("/audit?device={alpha}&limit=3"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mine = body.as_array().expect("a list of audit lines");
    assert_eq!(mine.len(), 3, "{mine:?}");
    assert!(
        mine.iter().all(|line| line["device_id"] == json!(alpha)),
        "{mine:?}"
    );
    let times: Vec<u64> = mine
        .iter()
        .filter_map(|line| line["ts_ms"].as_u64())
        .collect();
    assert_eq!(times, vec![START_MS + 5, START_MS + 4, START_MS + 3]);

    // More than alpha has: the scan crosses the rotation and stops at what exists.
    let (_, body) = send(
        fixture.app(),
        get(&format!("/audit?device={alpha}&limit=100"), Some(&session)),
    )
    .await;
    assert_eq!(
        body.as_array().expect("a list").len(),
        6,
        "the rotation is read when the current file has fewer matches"
    );
}

/// One audit line as a range test seeds it: the moment, the machine and the tool that tell it apart.
fn seeded_call(ts_ms: u64, device: &str, tool: &str) -> Value {
    json!({
        "ts_ms": ts_ms,
        "kind": "mcp",
        "device_id": device,
        "status": 200,
        "tool": tool,
        "caller": "client",
    })
}

/// The `ts_ms` of every line a range answer holds, newest first.
fn range_times(body: &Value) -> Vec<u64> {
    body["lines"]
        .as_array()
        .expect("a range answer holds its lines")
        .iter()
        .filter_map(|line| line["ts_ms"].as_u64())
        .collect()
}

/// **A RANGE IS A SET, NOT A FILTER.** The route returns the lines whose `ts_ms` is in `[from, to)`:
/// a line exactly at `from` belongs, a line exactly at `to` does not, and a line one millisecond
/// outside either end is not drawn. The device filter is applied to the same answer.
#[tokio::test]
async fn the_audit_range_answers_only_the_lines_inside_it() {
    let fixture = Fixture::new("audit-range");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let beta = "b2".repeat(32);
    let at = |offset: u64| START_MS + offset;
    let lines = vec![
        seeded_call(at(999), &alpha, "before-range"),
        seeded_call(at(1_000), &alpha, "at-from"),
        seeded_call(at(1_999), &beta, "inside-range"),
        seeded_call(at(2_000), &alpha, "at-to"),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit?from={}&to={}", at(1_000), at(2_000)),
            Some(&session),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        range_times(&body),
        vec![at(1_999), at(1_000)],
        "from is included, to is excluded, and the answer is newest first: {body}"
    );
    assert!(
        body.get("since_ms").is_none(),
        "the file starts before `from`, so the range is whole: {body}"
    );
    assert!(
        !body
            .get("bounded")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        "a four-line file cannot hit the scan bound: {body}"
    );
    assert_eq!(
        body["lines_read"],
        json!(4),
        "the scan reads through the line at `to` and stops on the one that proves `from`: {body}"
    );

    // The same range for one machine: the filter is the route's `device` rule, not the caller's.
    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit?from={}&to={}&device={alpha}", at(1_000), at(2_000)),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        range_times(&body),
        vec![at(1_000)],
        "another machine's in-range line is not this machine's answer: {body}"
    );
}

/// **A RANGE OLDER THAN THE FILE SAYS WHERE COVERAGE STARTS.** A rotation keeps one older
/// generation, but a range read is current-file-only (the day read's rule): the answer names the
/// file's oldest moment as `since_ms` instead of stitching two generations into a whole.
#[tokio::test]
async fn a_range_that_starts_before_the_file_says_since_its_oldest_line() {
    let fixture = Fixture::new("audit-range-since");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let at = |offset: u64| START_MS + offset;
    // The file starts an hour after the requested start: a rotation, or a console started later.
    let file_start = at(3_600_000);
    seed_audit_file(
        &fixture,
        "audit.jsonl",
        &[
            seeded_call(file_start, &alpha, "first"),
            seeded_call(file_start + 1_000, &alpha, "second"),
        ],
    );

    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit?from={}&to={}", at(0), at(7_200_000)),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(range_times(&body), vec![file_start + 1_000, file_start]);
    assert_eq!(
        body["since_ms"],
        json!(file_start),
        "the sentence can say since the file's oldest line: {body}"
    );

    // A range entirely before the file: no lines can be served, and the same start is stated
    // rather than a zero with no explanation.
    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit?from={}&to={}", at(0), at(1_000)),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(range_times(&body), Vec::<u64>::new());
    assert_eq!(
        body["since_ms"],
        json!(file_start),
        "an empty old range says where the file begins: {body}"
    );
}

/// **THE SCAN BOUND IS STATED, NOT HIDDEN.** More than 50,000 lines sit after `from`, so the
/// backwards scan stops at its bound before proving the range's start: the answer says `bounded`
/// and names the line its coverage begins at. The HTTP limit then takes the newest slice, and
/// `at_limit` says the range held more than the window asked for.
#[tokio::test]
async fn a_range_the_scan_bound_cut_says_so() {
    let fixture = Fixture::new("audit-range-bound");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let count = 50_001u64;
    let lines: Vec<Value> = (0..count)
        .map(|index| seeded_call(START_MS + index * 1_000, &alpha, "files.read"))
        .collect();
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, body) = send(
        fixture.app(),
        get(
            &format!(
                "/audit?from={START_MS}&to={}&limit=1000",
                START_MS + 100_000_000
            ),
            Some(&session),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body.get("bounded").and_then(Value::as_bool),
        Some(true),
        "the bound stopped the scan before `from` was proven"
    );
    assert_eq!(body["scan_limit"], json!(50_000));
    assert_eq!(body["lines_read"], json!(50_000));
    assert_eq!(
        body["since_ms"],
        json!(START_MS + 1_000),
        "coverage starts at the oldest line the bound let the scan read"
    );
    assert_eq!(
        body.get("at_limit").and_then(Value::as_bool),
        Some(true),
        "the range held more lines than the 1,000-line window"
    );
    let times = range_times(&body);
    assert_eq!(times.len(), 1_000, "the HTTP limit is the drawn window");
    assert_eq!(times[0], START_MS + (count - 1) * 1_000);
    assert_eq!(times[999], START_MS + (count - 1_000) * 1_000);
}

/// A malformed range is the console's JSON refusal: one endpoint is not a range, a start at or
/// after the end is not one either, and a value that is not a moment names no range.
#[tokio::test]
async fn a_malformed_range_is_a_json_refusal() {
    let fixture = Fixture::new("audit-range-bad");
    let session = fixture.authenticate().await;

    for query in [
        "from=1000",
        "to=2000",
        "from=2000&to=1000",
        "from=abc&to=1000",
        "from=1000&to=abc",
    ] {
        let (status, body) = send(
            fixture.app(),
            get(&format!("/audit?{query}"), Some(&session)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(body, json!({ "error": "invalid_range" }), "{query}");
    }
}

/// **A RANGE LEAVES AS A FILE, NOT AS A PAGE.** `GET /audit/export` answers the range's own lines as
/// JSON Lines, oldest first, with a filename that names both bounds and the headers that state what
/// the read actually covered. There is no header line in the body: every line is an audit line.
#[tokio::test]
async fn the_audit_export_is_chronological_ndjson_with_its_bounds_in_the_filename() {
    let fixture = Fixture::new("audit-export");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let beta = "b2".repeat(32);
    let at = |offset: u64| START_MS + offset;
    let lines = vec![
        seeded_call(at(999), &alpha, "before-range"),
        seeded_call(at(1_000), &alpha, "at-from"),
        seeded_call(at(1_999), &beta, "other-machine"),
        seeded_call(at(2_999), &alpha, "inside-range"),
        seeded_call(at(4_000), &alpha, "at-to"),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, headers, bytes) = send_bytes(
        fixture.app(),
        get(
            &format!(
                "/audit/export?from={}&to={}&device={alpha}",
                at(1_000),
                at(4_000)
            ),
            Some(&session),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/x-ndjson"),
        "the export is JSON Lines, not JSON and not text/plain"
    );
    assert_eq!(
        headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok()),
        Some(
            "attachment; filename=\"summrise-audit-19700101T001641.000Z_to_\
             19700101T001644.000Z_a1a1a1a1a1a1.ndjson\""
        ),
        "the filename names the requested bounds and the machine's short id"
    );
    assert_eq!(
        headers
            .get("x-audit-range")
            .and_then(|value| value.to_str().ok()),
        Some("from=1001000; to=1004000"),
        "the header states the bounds the read was asked for"
    );
    assert!(
        headers.get("x-audit-since").is_none(),
        "the file starts before `from`, so there is no late start to report"
    );
    assert!(
        headers.get("x-audit-bounded").is_none(),
        "the scan reached `from`, so the bound did not cut this answer"
    );

    let text = String::from_utf8(bytes.clone()).expect("the export is UTF-8");
    assert!(
        text.ends_with('\n'),
        "every line, including the last, ends with a newline"
    );
    let exported: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("every body line is a JSON audit line"))
        .collect();
    assert_eq!(
        exported
            .iter()
            .filter_map(|line| line["ts_ms"].as_u64())
            .collect::<Vec<_>>(),
        vec![at(1_000), at(2_999)],
        "oldest first, and the other machine's in-range line is filtered out: {text}"
    );
    assert!(
        exported.iter().all(|line| line.get("sentence").is_some()),
        "the file carries the same human sentence the range query serves: {text}"
    );

    // THE SAME LINES THE RANGE QUERY RETURNS. The export is not a second selection: reverse the
    // query's newest-first answer and it must equal the file's chronological one object for object.
    let (status, range) = send(
        fixture.app(),
        get(
            &format!(
                "/audit?from={}&to={}&device={alpha}&limit=1000",
                at(1_000),
                at(4_000)
            ),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mut newest_first = range["lines"]
        .as_array()
        .expect("the range's lines")
        .clone();
    newest_first.reverse();
    assert_eq!(
        exported, newest_first,
        "the file is the range query's lines, chronological"
    );

    // The device's short id is in the name; a fleet export has no device suffix.
    let (status, headers, _) = send_bytes(
        fixture.app(),
        get(
            &format!("/audit/export?from={}&to={}", at(1_000), at(4_000)),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok()),
        Some(
            "attachment; filename=\"summrise-audit-19700101T001641.000Z_to_\
             19700101T001644.000Z.ndjson\""
        ),
        "a fleet export names no machine"
    );
}

/// **A FILE THAT STARTS LATE SAYS WHERE IT STARTS.** The range's start is older than the current
/// file (a rotation), so the export carries the lines the file proves and `X-Audit-Since` names the
/// moment coverage begins. The filename still names the bounds that were asked for.
#[tokio::test]
async fn an_audit_export_that_starts_before_the_file_names_its_since() {
    let fixture = Fixture::new("audit-export-since");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let at = |offset: u64| START_MS + offset;
    let file_start = at(3_600_000);
    seed_audit_file(
        &fixture,
        "audit.jsonl",
        &[
            seeded_call(file_start, &alpha, "first"),
            seeded_call(file_start + 1_000, &alpha, "second"),
        ],
    );

    let (status, headers, bytes) = send_bytes(
        fixture.app(),
        get(
            &format!("/audit/export?from={}&to={}", at(0), at(7_200_000)),
            Some(&session),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get("x-audit-range")
            .and_then(|value| value.to_str().ok()),
        Some("from=1000000; to=8200000")
    );
    assert_eq!(
        headers
            .get("x-audit-since")
            .and_then(|value| value.to_str().ok()),
        Some(file_start.to_string().as_str()),
        "the header states the oldest moment the current file proves"
    );
    assert!(headers.get("x-audit-bounded").is_none());
    let text = String::from_utf8(bytes).expect("the export is UTF-8");
    let times: Vec<u64> = text
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(line).expect("a JSON line")["ts_ms"]
                .as_u64()
                .expect("a moment")
        })
        .collect();
    assert_eq!(
        times,
        vec![file_start, file_start + 1_000],
        "what the file holds, in chronological order"
    );
}

/// **A RANGE THE BOUND CANNOT COVER IS REFUSED, NOT SILENTLY SHORTENED.** The scan stops at 50,000
/// lines before proving the range's start, so the route answers 413 and names the bound; a file that
/// begins in the middle of the range would be a partial history wearing the range's name.
#[tokio::test]
async fn an_audit_export_the_scan_bound_cut_is_refused_and_names_the_bound() {
    let fixture = Fixture::new("audit-export-bound");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let count = 50_001u64;
    let lines: Vec<Value> = (0..count)
        .map(|index| seeded_call(START_MS + index * 1_000, &alpha, "files.read"))
        .collect();
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, headers, bytes) = send_bytes(
        fixture.app(),
        get(
            &format!(
                "/audit/export?from={START_MS}&to={}",
                START_MS + 100_000_000
            ),
            Some(&session),
        ),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "a range the scan bound cannot prove is refused"
    );
    assert_eq!(
        headers
            .get("x-audit-bounded")
            .and_then(|value| value.to_str().ok()),
        Some("50000"),
        "the refusal names the line bound it hit"
    );
    assert_eq!(
        headers
            .get("x-audit-range")
            .and_then(|value| value.to_str().ok()),
        Some("from=1000000; to=101000000")
    );
    assert!(
        headers.get(header::CONTENT_DISPOSITION).is_none(),
        "a refusal is not a downloadable file"
    );
    let refusal: Value =
        serde_json::from_slice(&bytes).expect("the refusal is the console's JSON error");
    assert_eq!(refusal["error"], json!("range_too_large"));
    assert!(
        refusal["message"]
            .as_str()
            .is_some_and(|message| message.contains("50,000-line scan bound")),
        "the sentence names the bound: {refusal}"
    );
}

/// The export parses its range exactly as `/audit` does: one endpoint is not a range, and a start at
/// or after the end is not one either.
#[tokio::test]
async fn a_malformed_export_range_is_a_json_refusal() {
    let fixture = Fixture::new("audit-export-bad");
    let session = fixture.authenticate().await;

    for query in [
        "from=1000",
        "to=2000",
        "from=2000&to=1000",
        "from=abc&to=1000",
    ] {
        let (status, _, bytes) = send_bytes(
            fixture.app(),
            get(&format!("/audit/export?{query}"), Some(&session)),
        )
        .await;
        let body: Value = serde_json::from_slice(&bytes).expect("a JSON refusal");
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(body, json!({ "error": "invalid_range" }), "{query}");
    }
}

/// Write `count` denial lines to the current file, oldest first, without going through the writer.
fn seed_denials(fixture: &Fixture, count: usize) {
    let lines: Vec<Value> = (0..count)
        .map(|index| {
            json!({
                "ts_ms": START_MS + index as u64,
                "kind": "denied",
                "status": 401,
                "detail": format!("seeded-{index}"),
            })
        })
        .collect();
    seed_audit_file(fixture, "denials.jsonl", &lines);
}

#[tokio::test]
async fn the_denials_route_requires_an_operator_session() {
    let fixture = Fixture::new("denials-no-session");

    let (status, body) = send(fixture.app(), get("/denials", None)).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
    let denied = denial_lines(&fixture)
        .pop()
        .expect("the refused read is itself a denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(401));
    assert_eq!(denied["detail"], json!("unauthorized"));
    assert!(
        audit_lines(&fixture).is_empty(),
        "an unauthenticated read never reaches the authenticated audit"
    );
}

#[tokio::test]
async fn the_denials_list_the_newest_lines_first() {
    let fixture = Fixture::new("denials-newest-first");

    let (status, _) = send(
        fixture.app(),
        post_json("/auth", json!({ "token": "00".repeat(32) })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send(fixture.app(), get("/fleet", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let session = fixture.authenticate().await;
    let (status, body) = send(fixture.app(), get("/denials", Some(&session))).await;

    assert_eq!(status, StatusCode::OK);
    let newest = body.as_array().expect("a list of denial lines");
    assert_eq!(newest.len(), 2);
    assert_eq!(newest[0]["kind"], json!("denied"));
    assert_eq!(newest[0]["detail"], json!("unauthorized"));
    assert_eq!(newest[1]["detail"], json!("bad_operator_token"));
    assert_eq!(newest[0]["ts_ms"], json!(START_MS));
}

#[tokio::test]
async fn a_denials_limit_of_one_is_the_newest_line() {
    let fixture = Fixture::new("denials-limit-one");
    let session = fixture.authenticate().await;
    seed_denials(&fixture, 2);

    let (status, body) = send(fixture.app(), get("/denials?limit=1", Some(&session))).await;

    assert_eq!(status, StatusCode::OK);
    let lines = body.as_array().expect("a list of denial lines");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["detail"], json!("seeded-1"));
}

#[tokio::test]
async fn a_denials_zero_limit_is_empty() {
    let fixture = Fixture::new("denials-limit-zero");
    let session = fixture.authenticate().await;
    seed_denials(&fixture, 2);

    let (status, body) = send(fixture.app(), get("/denials?limit=0", Some(&session))).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]));
}

#[tokio::test]
async fn a_malformed_denials_limit_is_a_json_refusal() {
    let fixture = Fixture::new("denials-bad-limit");
    let session = fixture.authenticate().await;

    let (status, body) = send(fixture.app(), get("/denials?limit=abc", Some(&session))).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({ "error": "invalid_limit" }),
        "the console's JSON refusal, not axum's plain rejection"
    );
}

#[tokio::test]
async fn a_denials_limit_above_the_max_is_clamped() {
    let fixture = Fixture::new("denials-limit-clamp");
    let session = fixture.authenticate().await;
    seed_denials(&fixture, 1001);

    let (status, body) = send(fixture.app(), get("/denials?limit=100000", Some(&session))).await;

    assert_eq!(status, StatusCode::OK);
    let lines = body.as_array().expect("a list of denial lines");
    assert_eq!(lines.len(), 1000, "the index is not an unbounded read");
    assert_eq!(lines[0]["detail"], json!("seeded-1000"));
    assert_eq!(
        lines[999]["detail"],
        json!("seeded-1"),
        "the newest 1000 lines, not the oldest"
    );
}

#[tokio::test]
async fn a_missing_or_empty_denial_log_is_an_empty_list() {
    let fixture = Fixture::new("denials-empty");
    let session = fixture.authenticate().await;

    let (status, body) = send(fixture.app(), get("/denials", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]), "no denial file has been written yet");

    seed_audit_file(&fixture, "denials.jsonl", &[]);
    let (status, body) = send(fixture.app(), get("/denials", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]));
}

#[tokio::test]
async fn the_grant_audit_line_records_the_destructive_flag() {
    let fixture = Fixture::new("audit-grant-destructive");
    let session = fixture.authenticate().await;
    let device_id = register_fixture_device(&fixture, &signing_key(0xa3)).await;

    fixture.create_grant(&session, &device_id, 60).await;
    fixture
        .create_grant_with_flag(&session, &device_id, &["files.write"], 60, true)
        .await;

    let lines = audit_lines(&fixture);
    let grants: Vec<&Value> = lines
        .iter()
        .filter(|line| line["kind"] == json!("grant"))
        .collect();
    assert_eq!(grants.len(), 2);
    assert_eq!(grants[0]["detail"], json!("allow_destructive=false"));
    assert_eq!(grants[1]["detail"], json!("allow_destructive=true"));
}
