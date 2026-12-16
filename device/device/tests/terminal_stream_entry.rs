#![cfg(unix)]
//! S2: the production terminal stream through the real hub entry, with no console.
//!
//! Two real `summrise-device` processes (a hub and node B) are joined through the in-process mesh
//! broker by the shared [`common::Fixture`]; the hub entry is driven over plain loopback HTTP with
//! a **real sign-in**: `--login-link` mints a one-time code, `GET /next?code=` redeems it and sets
//! the `summrise_entry` assertion cookie (no hand-built assertion, no test-only cookie).
//!
//! The test proves the S2 end state:
//! - a remote terminal stream travels hub entry → signed route + one-tool `terminal.read` child
//!   grant → mesh grant stream door → node B's terminal; the marker reaches the SSE viewer;
//! - the entry writes **one** `entry_route` row (`terminal.stream`, target peer, 200, bytes 0) and
//!   the target writes **one** allow audit pair under `terminal.read`, joined on the same trace;
//! - the hub's own device is served in-process through the same target admission/producer: one
//!   ingress row, one hub allow pair with peer = hub, no dial to node B;
//! - no cookie → 401, unknown/malformed device → uniform 503, both zero rows; a remote target
//!   pre-open refusal (unknown session) is the no-ack asymmetry: SSE 200 then `fault`, one entry
//!   row 200 and one node deny pair with the trace;
//! - the local (non-hub) entry mounts no stream route: local 404 `not_found`, zero rows.
//!
//! Setup writes the PTYs through the devices' loopback terminal APIs (fixture setup only; the
//! stream still goes through the real entry → mesh → target admission), so no page `/mcp` bridge
//! or destructive consent (F1) is involved: `terminal.read` is non-destructive.

mod common;

use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};

use common::*;

const PATIENCE: Duration = Duration::from_secs(15);

/// Snapshot the audit counts a refusal must not move.
#[derive(Debug)]
struct Counts {
    ingress: usize,
    hub_begins: usize,
    node_begins: usize,
}

fn counts(fx: &Fixture) -> Counts {
    Counts {
        ingress: ingress_rows(&fx.hub_events()).len(),
        hub_begins: begins(&fx.hub_events()).len(),
        node_begins: begins(&fx.node_events()).len(),
    }
}

/// Assert no new ingress, hub begin or node begin row appeared since `before`.
async fn assert_unchanged(fx: &Fixture, before: &Counts, what: &str) {
    settle().await;
    let now = counts(fx);
    assert_eq!(now.ingress, before.ingress, "{what}: no new ingress row");
    assert_eq!(
        now.hub_begins, before.hub_begins,
        "{what}: no new hub begin"
    );
    assert_eq!(
        now.node_begins, before.node_begins,
        "{what}: no new node begin"
    );
}

/// A real sign-in through the entry: `--login-link` mints a one-time code, `GET /next?code=`
/// redeems it with a 303 and the two cookies. Returns the `summrise_entry` assertion cookie value.
async fn real_login(fx: &Fixture) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_summrise-device"));
    // The children read only the fixture's explicit environment; a stray SUMMRISE_* variable must
    // not steer the one-shot either.
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("SUMMRISE_") {
            command.env_remove(key);
        }
    }
    let output = command
        .arg("--login-link")
        .arg(&fx.hub_entry_url)
        .arg("--data")
        .arg(fx.hub_data())
        .output()
        .expect("the --login-link one-shot runs");
    assert!(
        output.status.success(),
        "--login-link failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("--login-link stdout is UTF-8");
    let link = stdout
        .lines()
        .find(|line| !line.trim().is_empty())
        .expect("--login-link prints one link")
        .trim();
    let prefix = format!("{}?code=", fx.hub_entry_url);
    let code = link
        .strip_prefix(&prefix)
        .unwrap_or_else(|| panic!("the login link is {prefix}<code>, got {link}"));
    assert_eq!(code.len(), 64, "a 64-hex login code: {link}");

    // Redeem through `/next` without following the 303, so the Set-Cookie is observable.
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("a no-redirect client");
    let response = client
        .get(format!("{}/next?code={code}", fx.hub_entry_url))
        .send()
        .await
        .expect("GET /next answers");
    assert_eq!(response.status(), 303, "a login code redeems with a 303");
    let cookie = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|value| {
            let text = value.to_str().ok()?;
            let rest = text.strip_prefix("summrise_entry=")?;
            Some(rest.split(';').next().unwrap_or_default().to_owned())
        })
        .expect("the sign-in sets the summrise_entry assertion cookie");
    assert!(!cookie.is_empty(), "the assertion cookie is not empty");
    cookie
}

/// Create one PTY on a device's loopback terminal API (fixture setup, not an admission bypass).
async fn create_pty(fx: &Fixture, local_url: &str) -> String {
    let response = fx
        .client()
        .post(format!("{local_url}/api/terminal/create"))
        .header("origin", local_url)
        .header("content-type", "application/json")
        .body(json!({ "kind": "pty", "shell": "/bin/cat" }).to_string())
        .send()
        .await
        .expect("loopback terminal create");
    let status = response.status().as_u16();
    let text = response.text().await.expect("create body");
    assert_eq!(status, 200, "create pty on {local_url}: {text}");
    let body: Value = serde_json::from_str(&text).expect("create body is JSON");
    body["id"]
        .as_str()
        .unwrap_or_else(|| panic!("a live session id: {text}"))
        .to_owned()
}

/// Write the marker into a PTY through the loopback terminal API.
async fn write_pty(fx: &Fixture, local_url: &str, session: &str, data: &str) {
    let response = fx
        .client()
        .post(format!("{local_url}/api/terminal/{session}/write"))
        .header("origin", local_url)
        .header("content-type", "application/json")
        .body(json!({ "data": data }).to_string())
        .send()
        .await
        .expect("loopback terminal write");
    let status = response.status().as_u16();
    let text = response.text().await.expect("write body");
    assert_eq!(status, 200, "write pty on {local_url}: {text}");
}

/// Send EOF (`Ctrl-D`) to a PTY through the loopback terminal API: `cat` exits naturally, the
/// session ends with its exit facts, and the producer writes the terminal `end` event and closes
/// its allow pair with `ok: true` (closing the session instead removes it from the registry, which
/// would fault the in-flight read).
async fn eof_pty(fx: &Fixture, local_url: &str, session: &str) {
    let response = fx
        .client()
        .post(format!("{local_url}/api/terminal/{session}/write"))
        .header("origin", local_url)
        .header("content-type", "application/json")
        .body(json!({ "data": "\u{4}" }).to_string())
        .send()
        .await
        .expect("loopback terminal eof");
    let status = response.status().as_u16();
    let text = response.text().await.expect("eof body");
    assert_eq!(status, 200, "send EOF to pty on {local_url}: {text}");
}

/// `GET <hub entry>/terminal/<device>/<session>/stream?from=0` with an optional real cookie.
async fn open_stream(
    fx: &Fixture,
    cookie: Option<&str>,
    device: &str,
    session: &str,
) -> reqwest::Response {
    let url = fx.entry(&format!("/terminal/{device}/{session}/stream?from=0"));
    let mut request = fx.client().get(url).header("accept", "text/event-stream");
    if let Some(cookie) = cookie {
        request = request.header("cookie", format!("summrise_entry={cookie}"));
    }
    request.send().await.expect("the stream request answers")
}

/// Read SSE chunks until `needle` appears in the accumulated body.
async fn read_until(response: &mut reqwest::Response, needle: &str, collected: &mut Vec<u8>) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        if String::from_utf8_lossy(collected).contains(needle) {
            return;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for {needle:?}: {}",
            String::from_utf8_lossy(collected)
        );
        let chunk = tokio::time::timeout(remaining, response.chunk())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "timed out waiting for {needle:?}: {}",
                    String::from_utf8_lossy(collected)
                )
            })
            .expect("the stream read")
            .unwrap_or_else(|| {
                panic!(
                    "the stream ended before {needle:?}: {}",
                    String::from_utf8_lossy(collected)
                )
            });
        collected.extend_from_slice(&chunk);
    }
}

/// Drain the SSE body to its end (the producer's terminal frame ends the relay).
async fn drain(response: &mut reqwest::Response, collected: &mut Vec<u8>, what: &str) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "{what}: timed out draining: {}",
            String::from_utf8_lossy(collected)
        );
        match tokio::time::timeout(remaining, response.chunk()).await {
            Ok(Ok(Some(chunk))) => collected.extend_from_slice(&chunk),
            Ok(Ok(None)) => return,
            Ok(Err(error)) => panic!("{what}: stream read failed: {error}"),
            Err(_) => panic!(
                "{what}: timed out draining: {}",
                String::from_utf8_lossy(collected)
            ),
        }
    }
}

/// Wait until the hub has exactly `expected` ingress rows and return the newest.
async fn wait_for_hub_ingress(fx: &Fixture, expected: usize) -> Value {
    wait_until("the stream ingress row", || {
        ingress_rows(&fx.hub_events()).len() >= expected
    })
    .await;
    let rows = ingress_rows(&fx.hub_events());
    assert_eq!(
        rows.len(),
        expected,
        "exactly {expected} ingress rows: {rows:?}"
    );
    rows.last().expect("an ingress row").clone()
}

/// Wait for the target's one deny pair for `trace` and return `(begin, end)`.
async fn wait_deny_pair(fx: &Fixture, trace: &str, node: bool) -> (Value, Value) {
    let events = || {
        if node {
            fx.node_events()
        } else {
            fx.hub_events()
        }
    };
    wait_until("the target deny begin", || {
        !begin_for_trace(&events(), trace).is_empty()
    })
    .await;
    let rows = events();
    let begins = begin_for_trace(&rows, trace);
    assert_eq!(begins.len(), 1, "one target begin for {trace}: {begins:?}");
    let begin = begins[0].clone();
    let id = begin["id"].as_u64().expect("the target begin id is a u64");
    wait_until("the target deny end", || {
        !end_for_id(&events(), id).is_empty()
    })
    .await;
    let rows = events();
    let ends = end_for_id(&rows, id);
    assert_eq!(ends.len(), 1, "one target end for id {id}: {ends:?}");
    (begin, ends[0].clone())
}

/// **A REMOTE TERMINAL STREAM TRAVELS HUB ENTRY → MESH → NODE B WITH ONE ROW AND ONE ALLOW PAIR,
/// NO CONSOLE, AND THE CLOSED REFUSALS WRITE ZERO ROWS.**
#[tokio::test(flavor = "multi_thread")]
async fn a_remote_terminal_stream_travels_the_hub_entry_to_node_b_with_one_row_and_one_pair() {
    let fx = Fixture::start().await;
    let cookie = real_login(&fx).await;
    let session = create_pty(&fx, &fx.node_url).await;
    write_pty(&fx, &fx.node_url, &session, "S2REMOTE\n").await;

    // ---- remote leg: hub entry -> mesh grant stream door -> node B ----
    let before = counts(&fx);
    let mut response = open_stream(&fx, Some(&cookie), &fx.node_id, &session).await;
    assert_eq!(
        response.status(),
        200,
        "the production terminal stream opens"
    );
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("text/event-stream"),
        "the terminal stream is SSE"
    );
    let mut collected = Vec::new();
    read_until(&mut response, "S2REMOTE", &mut collected).await;
    let text = String::from_utf8_lossy(&collected).into_owned();
    assert!(
        text.contains("event: output"),
        "the marker arrives in an output event: {text}"
    );
    eof_pty(&fx, &fx.node_url, &session).await;
    drain(&mut response, &mut collected, "remote stream").await;
    let text = String::from_utf8_lossy(&collected).into_owned();
    assert!(
        text.contains("event: end"),
        "the natural session end relays the terminal `end` event: {text}"
    );
    drop(response);

    // One hub ingress row at open: the resolved peer, 200, bytes 0, a 32-hex trace.
    let row = wait_for_hub_ingress(&fx, before.ingress + 1).await;
    let trace = row["trace"].as_str().expect("the ingress trace").to_owned();
    assert_eq!(trace.len(), 32, "a 32-hex trace: {row}");
    assert!(
        trace
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
        "lowercase hex trace: {row}"
    );
    assert_eq!(row["route"], "terminal.stream", "{row}");
    assert_eq!(row["target"], fx.node_id, "{row}");
    assert_eq!(row["status"], 200, "{row}");
    assert_eq!(row["bytes"], 0, "the open-time row keeps bytes 0: {row}");
    assert!(
        row["latency_ms"].is_u64(),
        "the open latency is recorded: {row}"
    );

    // Node B's one allow pair: under `terminal.read`, peer = the hub, joined on the same trace.
    wait_until("the node terminal.read begin", || {
        !begin_for_trace(&fx.node_events(), &trace).is_empty()
    })
    .await;
    let node_events = fx.node_events();
    let begin_id = begin_for_trace(&node_events, &trace)[0]["id"]
        .as_u64()
        .expect("the node begin id");
    wait_until("the node terminal.read end", || {
        !end_for_id(&fx.node_events(), begin_id).is_empty()
    })
    .await;
    let node_events = fx.node_events();
    let (begin, end, _) = assert_target_pair(&node_events, &trace, Some(&fx.hub_id));
    assert_eq!(begin["tool"], "terminal.read", "{begin}");
    assert_eq!(begin["decision"], "allow", "{begin}");
    assert_eq!(
        begin["call"], trace,
        "the target begin carries the entry trace: {begin}"
    );
    assert_eq!(begin["transport"], "mesh", "{begin}");
    assert_eq!(end["ok"], true, "{end}");
    assert_eq!(end["transport"], "mesh", "{end}");
    let terminal_read_begins = node_events
        .iter()
        .filter(|row| row["event"] == "begin" && row["tool"] == "terminal.read")
        .count();
    assert_eq!(
        terminal_read_begins, 1,
        "one audit pair for the whole stream, never per chunk: {node_events:?}"
    );
    assert!(
        !fx.hub_events()
            .iter()
            .chain(fx.node_events().iter())
            .any(|row| row["tool"]
                .as_str()
                .is_some_and(|tool| tool.starts_with("console"))),
        "no console process or row took part"
    );

    // ---- no cookie: 401 `entry_auth_required`, zero rows ----
    let before = counts(&fx);
    let response = open_stream(&fx, None, &fx.node_id, "session-999999").await;
    assert_eq!(response.status(), 401, "no cookie is refused at the gate");
    let body = response.text().await.expect("401 body");
    assert!(
        body.contains("entry_auth_required"),
        "closed auth body: {body}"
    );
    assert_unchanged(&fx, &before, "no cookie").await;

    // ---- unknown and malformed device ids: the same uniform 503, zero rows, no echoed id ----
    for presented in ["ab".repeat(32), "not-a-device".to_owned()] {
        let before = counts(&fx);
        let response = open_stream(&fx, Some(&cookie), &presented, "session-999999").await;
        assert_eq!(
            response.status(),
            503,
            "device {presented}: uniform closed 503"
        );
        let body = response.text().await.expect("503 body");
        let json: Value = serde_json::from_str(&body).expect("closed 503 body");
        assert_eq!(json["error"], "entry_upstream_unavailable", "{body}");
        assert_eq!(json["route"], "terminal.stream", "{body}");
        assert!(
            !body.contains(&presented),
            "the refusal never echoes the presented id: {body}"
        );
        assert_unchanged(&fx, &before, &format!("device {presented}")).await;
    }

    // ---- remote target pre-open refusal: the no-ack asymmetry - SSE 200 then fault, one entry
    // row 200, and one node deny pair sharing the trace ----
    let before = counts(&fx);
    let mut response = open_stream(&fx, Some(&cookie), &fx.node_id, "session-999999").await;
    assert_eq!(
        response.status(),
        200,
        "the no-ack stream open has already answered SSE 200"
    );
    let mut collected = Vec::new();
    drain(&mut response, &mut collected, "remote refusal stream").await;
    let text = String::from_utf8_lossy(&collected).into_owned();
    assert!(
        text.contains("event: fault"),
        "a target pre-open refusal faults the SSE: {text}"
    );
    assert!(
        text.contains("entry_upstream_unavailable"),
        "the fault carries the closed upstream code: {text}"
    );
    drop(response);
    let row = wait_for_hub_ingress(&fx, before.ingress + 1).await;
    let trace = row["trace"].as_str().expect("the refusal trace").to_owned();
    assert_eq!(row["route"], "terminal.stream", "{row}");
    assert_eq!(row["target"], fx.node_id, "{row}");
    assert_eq!(
        row["status"], 200,
        "the entry row was written at open: {row}"
    );
    assert_eq!(row["bytes"], 0, "{row}");
    let (begin, end) = wait_deny_pair(&fx, &trace, true).await;
    assert_eq!(begin["tool"], "terminal.read", "{begin}");
    assert_eq!(begin["decision"], "deny", "{begin}");
    assert_eq!(begin["call"], trace, "{begin}");
    assert_eq!(begin["peer"], fx.hub_id, "{begin}");
    assert_eq!(begin["transport"], "mesh", "{begin}");
    assert_eq!(end["ok"], false, "{end}");
    assert_eq!(end["error_kind"], "unknown_session", "{end}");
    assert_eq!(
        begin_for_trace(&fx.node_events(), &trace).len(),
        1,
        "exactly one deny begin for the trace"
    );
    assert_eq!(
        fx.node_events()
            .iter()
            .filter(|row| row["tool"] == "terminal.read"
                && row["event"] == "begin"
                && row["call"] == trace)
            .count(),
        1,
        "no allow begin for the refused stream"
    );

    // ---- local (non-hub) entry: no stream route, local 404 `not_found`, zero rows ----
    let before = counts(&fx);
    let response = fx
        .client()
        .get(format!(
            "{}/terminal/{}/session-999999/stream",
            fx.node_url, fx.node_id
        ))
        .send()
        .await
        .expect("the local entry answers");
    assert_eq!(
        response.status(),
        404,
        "the node's local entry mounts no /terminal/... route"
    );
    let body = response.text().await.expect("404 body");
    let json: Value = serde_json::from_str(&body).expect("local 404 body");
    assert_eq!(json["error"], "not_found", "{body}");
    assert_unchanged(&fx, &before, "local entry").await;
}

/// **THE HUB'S OWN DEVICE RUNS IN-PROCESS THROUGH THE SAME TARGET ADMISSION AND PRODUCER**: one
/// ingress row, one hub allow pair with peer = hub and the shared trace, no mesh dial, no node row.
#[tokio::test(flavor = "multi_thread")]
async fn a_self_terminal_stream_runs_in_process_with_one_row_and_one_pair() {
    let fx = Fixture::start().await;
    let cookie = real_login(&fx).await;
    let session = create_pty(&fx, &fx.hub_local_url).await;
    write_pty(&fx, &fx.hub_local_url, &session, "S2SELF\n").await;

    let before = counts(&fx);
    let mut response = open_stream(&fx, Some(&cookie), &fx.hub_id, &session).await;
    assert_eq!(response.status(), 200, "the self terminal stream opens");
    let mut collected = Vec::new();
    read_until(&mut response, "S2SELF", &mut collected).await;
    let text = String::from_utf8_lossy(&collected).into_owned();
    assert!(text.contains("event: output"), "the marker crosses: {text}");
    eof_pty(&fx, &fx.hub_local_url, &session).await;
    drain(&mut response, &mut collected, "self stream").await;
    let text = String::from_utf8_lossy(&collected).into_owned();
    assert!(
        text.contains("event: end"),
        "the natural session end relays the terminal `end` event: {text}"
    );
    drop(response);

    let row = wait_for_hub_ingress(&fx, before.ingress + 1).await;
    let trace = row["trace"]
        .as_str()
        .expect("the self ingress trace")
        .to_owned();
    assert_eq!(trace.len(), 32, "a 32-hex trace: {row}");
    assert_eq!(row["route"], "terminal.stream", "{row}");
    assert_eq!(row["target"], fx.hub_id, "{row}");
    assert_eq!(row["status"], 200, "{row}");
    assert_eq!(row["bytes"], 0, "{row}");

    wait_until("the hub self terminal.read begin", || {
        !begin_for_trace(&fx.hub_events(), &trace).is_empty()
    })
    .await;
    let hub_events = fx.hub_events();
    let begin_id = begin_for_trace(&hub_events, &trace)[0]["id"]
        .as_u64()
        .expect("the hub begin id");
    wait_until("the hub self terminal.read end", || {
        !end_for_id(&fx.hub_events(), begin_id).is_empty()
    })
    .await;
    let hub_events = fx.hub_events();
    let (begin, end, _) = assert_target_pair(&hub_events, &trace, Some(&fx.hub_id));
    assert_eq!(begin["tool"], "terminal.read", "{begin}");
    assert_eq!(begin["decision"], "allow", "{begin}");
    assert_eq!(begin["call"], trace, "{begin}");
    assert_eq!(begin["transport"], "mesh", "{begin}");
    assert_eq!(end["ok"], true, "{end}");
    let terminal_read_begins = hub_events
        .iter()
        .filter(|row| row["event"] == "begin" && row["tool"] == "terminal.read")
        .count();
    assert_eq!(
        terminal_read_begins, 1,
        "one audit pair for the whole self stream: {hub_events:?}"
    );
    assert_eq!(
        begins(&fx.node_events()).len(),
        before.node_begins,
        "the self leg dialed no peer and wrote no node row"
    );
}
