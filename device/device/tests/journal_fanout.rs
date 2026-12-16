#![cfg(unix)]
//! T5 `journal_fanout`: the real-process hub-entry J-read and no-console two-device proof.
//!
//! This target reuses the shared O23 two-process fixture in `tests/common/mod.rs` (a real hub A,
//! a real node B, an in-process broker/relay and the hub's real control store). It does **not**
//! start a console process or open a console channel; the browser signs in through the real
//! one-time login-code flow (`summrise-device --login-link` → `<control>/login.code` → `/next`),
//! and every J read is driven over the hub entry with that assertion cookie.
//!
//! What the nine tests prove:
//! 1. the real login-code session is a hub-scope admin browser session, and one `/mcp/all`
//!    aggregate call to node B writes one hub `mcp.aggregate` ingress row, one target allow
//!    begin/end pair at B and one `mcp` row in the hub audit index (`audit.db`), which keeps
//!    answering after node B is stopped;
//! 2. one remote `/journal/read` writes one ingress row, one target `journal.read` pair and zero
//!    journal rows at B;
//! 3. `/journal/day` and `/audit/join` do the same with their own ingress routes and target tools
//!    (`journal.day`, `journal.get`), and query refusals write no rows;
//! 4. self reads of the hub's own device run in-process with zero ingress/target/audit rows;
//! 5. removed, unknown and malformed device ids share one byte-identical 404 `unknown_device`
//!    with zero rows; missing `device` is 400 `device_required`;
//! 6. a stopped node B (production presence stays `Unknown`, no injection) fails closed as
//!    503/504 with one ingress row and no target pair;
//! 7. the ownership-only J read still answers 200 under a strict workspace policy that refuses
//!    the aggregate MCP call to the same node;
//! 8. no console process, console link flag, console channel request or `sessions.json` exists;
//!    node B carries only the console-free boot credential, never a `console.json` link (S5 P4)
//!    in the fixture (node B's two data-only pin files are the documented pre-S5 P4 F3 exception);
//! 9. no cookie or a wrong/expired/tampered/foreign-workspace assertion is the 401
//!    `entry_auth_required` family with zero rows on every J route.
//!
//! Build/run the pin as documented in `tests/common/mod.rs`.

mod common;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use summrise_protocol::PrincipalAssertion;

use common::*;

// ---------------------------------------------------------------------------------------------
// Small HTTP / row / process helpers for this target (the fixture seam lives in common)
// ---------------------------------------------------------------------------------------------

/// Capture one response into the shared [`HttpResponse`] shape.
async fn capture(response: reqwest::Response) -> HttpResponse {
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .bytes()
        .await
        .unwrap_or_else(|error| panic!("reading the response body failed: {error}"))
        .to_vec();
    HttpResponse {
        status,
        headers,
        body,
    }
}

/// `GET url`, optionally with a `Cookie` header.
async fn get_url(client: &reqwest::Client, url: &str, cookie: Option<&str>) -> HttpResponse {
    let mut request = client.get(url);
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    let response = request
        .send()
        .await
        .unwrap_or_else(|error| panic!("GET {url} failed: {error}"));
    capture(response).await
}

/// `GET` on the hub entry.
async fn get_entry(fx: &Fixture, cookie: Option<&str>, path: &str) -> HttpResponse {
    get_url(fx.client(), &fx.entry(path), cookie).await
}

/// Every target `end` row in `events`.
fn ends(events: &[Value]) -> Vec<&Value> {
    events.iter().filter(|row| row["event"] == "end").collect()
}

/// Wait for exactly one new ingress row and return it.
async fn next_ingress(fx: &Fixture, before: usize) -> Value {
    wait_until("one new ingress row", || {
        ingress_rows(&fx.hub_events()).len() > before
    })
    .await;
    let rows = ingress_rows(&fx.hub_events());
    assert_eq!(
        rows.len(),
        before + 1,
        "exactly one new ingress row: {rows:?}"
    );
    rows.last().expect("an ingress row").clone()
}

/// Wait for exactly one target audit pair on node B for `trace`.
async fn wait_node_pair(fx: &Fixture, trace: &str, expected_peer: Option<&str>) -> (Value, Value) {
    wait_until(&format!("node B begin for {trace}"), || {
        !begin_for_trace(&fx.node_events(), trace).is_empty()
    })
    .await;
    let id = {
        let events = fx.node_events();
        let begins = begin_for_trace(&events, trace);
        assert_eq!(
            begins.len(),
            1,
            "exactly one node B begin for trace {trace}: {begins:?}"
        );
        begins[0]["id"]
            .as_u64()
            .unwrap_or_else(|| panic!("the node B begin id is a u64: {}", begins[0]))
    };
    wait_until(&format!("node B end for {trace}"), || {
        !end_for_id(&fx.node_events(), id).is_empty()
    })
    .await;
    let events = fx.node_events();
    let (begin, end, _) = assert_target_pair(&events, trace, expected_peer);
    (begin.clone(), end.clone())
}

/// The hub's audit-index lines through the real `GET /audit` route (newest first).
async fn audit_rows(fx: &Fixture, cookie: &str) -> Vec<Value> {
    let answer = get_entry(fx, Some(cookie), "/audit?limit=1000").await;
    assert_eq!(answer.status(), 200, "GET /audit: {}", answer.text());
    answer
        .json()
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("the audit list is an array: {}", answer.text()))
}

/// Wait for the `mcp` audit-index row joined to `trace`.
async fn wait_for_mcp_row(fx: &Fixture, cookie: &str, trace: &str) -> Value {
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let rows = audit_rows(fx, cookie).await;
        if let Some(row) = rows
            .iter()
            .find(|row| row["kind"] == "mcp" && row["trace"] == trace)
        {
            return row.clone();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the mcp audit row for trace {trace}: {rows:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Wait for a `denied` audit-index row whose `detail` is `detail`.
async fn wait_for_denied_row(fx: &Fixture, cookie: &str, detail: &str) -> Value {
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let rows = audit_rows(fx, cookie).await;
        if let Some(row) = rows
            .iter()
            .find(|row| row["kind"] == "denied" && row["detail"] == detail)
        {
            return row.clone();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the denied audit row ({detail}): {rows:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// The seeded control token's record id, by name (never its secret).
fn token_id_named(fx: &Fixture, name: &str) -> String {
    let text = fs::read_to_string(fx.hub_data().join("control/tokens.json"))
        .expect("the fixture tokens file exists");
    let records: Vec<Value> = serde_json::from_str(&text).expect("tokens.json is a JSON list");
    records
        .iter()
        .find(|record| record["name"] == name)
        .and_then(|record| record["id"].as_str())
        .unwrap_or_else(|| panic!("the fixture token {name} is in tokens.json"))
        .to_owned()
}

/// The node's own local journal window (self-scope, loopback, no credential).
async fn node_journal(fx: &Fixture, limit: u32) -> Value {
    let answer = get_url(
        fx.client(),
        &format!("{}/journal/read?limit={limit}", fx.node_url),
        None,
    )
    .await;
    assert_eq!(
        answer.status(),
        200,
        "GET node /journal/read: {}",
        answer.text()
    );
    answer.json()
}

/// The hub's own local journal window (the same in-process bus the self reads serve).
async fn hub_local_journal(fx: &Fixture, limit: u32) -> Value {
    let answer = get_url(
        fx.client(),
        &format!("{}/journal/read?limit={limit}", fx.hub_local_url),
        None,
    )
    .await;
    assert_eq!(
        answer.status(),
        200,
        "GET hub local /journal/read: {}",
        answer.text()
    );
    answer.json()
}

/// `POST /workspace/policy` through the public control route with the login cookie and the
/// entry's own loopback Origin (the same-origin rule the page's own fetch carries).
async fn set_workspace_policy(fx: &Fixture, cookie: &str, policy: &str) -> Value {
    let origin = fx.hub_entry_url.clone();
    let answer = fx
        .post_raw(
            "/workspace/policy",
            &[
                ("content-type", "application/json"),
                ("cookie", cookie),
                ("origin", origin.as_str()),
            ],
            json!({ "policy": policy }).to_string(),
        )
        .await;
    assert_eq!(
        answer.status(),
        200,
        "POST /workspace/policy {policy}: {}",
        answer.text()
    );
    answer.json()
}

/// Encode an assertion envelope as the cookie value the entry writes (base64url, no padding).
fn encode_assertion_cookie(envelope: &summrise_protocol::AssertionEnvelope) -> String {
    let bytes =
        serde_json::to_vec(&envelope.to_value()).expect("the assertion envelope serializes");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Re-sign the decoded login assertion under the fixture's epoch-1 subkey after `mutate`.
fn resigned_assertion_cookie(
    signed: &SignedIn,
    mutate: impl FnOnce(&mut PrincipalAssertion),
) -> String {
    let mut envelope = decode_entry_assertion(signed.assertion_cookie());
    mutate(&mut envelope.assertion);
    let subkey = SigningKey::from_bytes(&SUBKEY_SEED);
    envelope.signature = hex(&subkey
        .sign(envelope.assertion.canonical_message().as_bytes())
        .to_bytes());
    encode_assertion_cookie(&envelope)
}

/// The real login assertion with one hex digit of its signature flipped (tampered cookie).
fn tampered_assertion_cookie(signed: &SignedIn) -> String {
    let mut envelope = decode_entry_assertion(signed.assertion_cookie());
    let mut signature = envelope.signature.into_bytes();
    signature[0] = if signature[0] == b'0' { b'1' } else { b'0' };
    envelope.signature = String::from_utf8(signature).expect("hex is ASCII");
    encode_assertion_cookie(&envelope)
}

/// A process row from `ps` (`-ww -eo pid=,ppid=,args=`).
#[derive(Clone, Debug)]
struct ProcessRow {
    pid: u32,
    ppid: u32,
    argv0: String,
    args: Vec<String>,
}

/// The process table as `ps` reports it.
fn process_table() -> Vec<ProcessRow> {
    let output = std::process::Command::new("ps")
        .args(["-ww", "-eo", "pid=,ppid=,args="])
        .output()
        .expect("ps runs");
    assert!(output.status.success(), "ps -eo pid,ppid,args succeeds");
    let text = String::from_utf8_lossy(&output.stdout);
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() {
            continue;
        }
        let pid_end = line.find(char::is_whitespace).expect("a pid field");
        let pid: u32 = line[..pid_end].parse().expect("a numeric pid");
        let rest = line[pid_end..].trim_start();
        let ppid_end = rest.find(char::is_whitespace).expect("a ppid field");
        let ppid: u32 = rest[..ppid_end].parse().expect("a numeric ppid");
        let args_text = rest[ppid_end..].trim_start();
        let args: Vec<String> = args_text.split_whitespace().map(str::to_owned).collect();
        let Some(argv0) = args.first().cloned() else {
            continue;
        };
        rows.push(ProcessRow {
            pid,
            ppid,
            argv0,
            args,
        });
    }
    rows
}

/// Every descendant process of `root` (excluding `root` itself), from `ps`.
fn descendants_of(root: u32) -> Vec<ProcessRow> {
    let table = process_table();
    let mut children: HashMap<u32, Vec<usize>> = HashMap::new();
    for (index, row) in table.iter().enumerate() {
        children.entry(row.ppid).or_default().push(index);
    }
    let mut descendants = Vec::new();
    let mut stack = vec![root];
    while let Some(pid) = stack.pop() {
        if let Some(indexes) = children.get(&pid) {
            for &index in indexes {
                let row = table[index].clone();
                stack.push(row.pid);
                descendants.push(row);
            }
        }
    }
    descendants
}

/// Recursively collect every file under `dir`.
fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()));
    for entry in entries {
        let entry = entry.expect("a directory entry");
        let path = entry.path();
        if entry.metadata().expect("entry metadata").is_dir() {
            collect_files(&path, files);
        } else {
            files.push(path);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// 1. Real login code + /mcp/all: one ingress, one target pair, one audit-index row
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_real_login_code_signs_in_and_mcp_all_writes_one_audit_row_and_one_target_pair() {
    let mut fx = Fixture::start().await;
    let signed = fx.sign_in_with_login_code().await;
    let cookie = signed.cookie.as_str();

    // The real login-code exchange mints the workspace owner (admin) session at the hub scope.
    let session = get_entry(&fx, Some(cookie), "/session").await;
    assert_eq!(session.status(), 200, "GET /session: {}", session.text());
    let session = session.json();
    assert_eq!(session["authenticated"], true, "{session}");
    assert_eq!(session["via"], "entry", "{session}");
    assert_eq!(session["scope"], "hub", "{session}");
    assert_eq!(
        session["role"], "admin",
        "the login code is the operator/owner admin session: {session}"
    );
    assert_eq!(session["workspace"], fx.workspace_hex, "{session}");
    assert!(
        session["principal_id"]
            .as_str()
            .is_some_and(|id| id.len() == 32),
        "the session names a principal id: {session}"
    );

    let before_ingress = ingress_rows(&fx.hub_events()).len();
    let before_hub_begins = begins(&fx.hub_events()).len();
    let before_hub_ends = ends(&fx.hub_events()).len();
    let before_node_begins = begins(&fx.node_events()).len();
    let before_node_ends = ends(&fx.node_events()).len();
    let day_before = get_entry(&fx, Some(cookie), "/audit/day").await;
    assert_eq!(
        day_before.status(),
        200,
        "GET /audit/day: {}",
        day_before.text()
    );
    let day_before = day_before.json();

    // One aggregate `/mcp/all` `state.get` to node B with the fleet token.
    let body = tools_call(1, "state.get", json!({ "device": fx.node_id }));
    let response = fx
        .mcp("/mcp/all", Some(&fx.fleet_token), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    assert_state_ok(&response);

    // One hub ingress row (`mcp.aggregate`, target B peer, 200, bytes = body length, 32-hex trace).
    let ingress = next_ingress(&fx, before_ingress).await;
    let trace = ingress["trace"]
        .as_str()
        .unwrap_or_else(|| panic!("the ingress trace is a string: {ingress}"))
        .to_owned();
    assert_eq!(trace.len(), 32, "the trace is a 32-hex join key");
    let hub_events = fx.hub_events();
    let row = single_ingress(&hub_events, &trace, "mcp.aggregate", &fx.node_id, 200);
    assert_eq!(
        row["bytes"].as_u64(),
        Some(response.body.len() as u64),
        "the ingress row's bytes equal the response body length"
    );
    assert_eq!(
        begins(&hub_events).len(),
        before_hub_begins,
        "a remote target call writes no hub target pair"
    );
    assert_eq!(
        ends(&hub_events).len(),
        before_hub_ends,
        "a remote target call writes no hub target end"
    );
    assert!(
        begin_for_trace(&hub_events, &trace).is_empty(),
        "the hub is the ingress, not the target"
    );

    // Exactly one allow begin + one matching end at node B, peer = the hub id, tool state.get.
    let (begin, end) = wait_node_pair(&fx, &trace, Some(&fx.hub_id)).await;
    assert_eq!(begin["decision"], "allow", "{begin}");
    assert_eq!(begin["tool"], "state.get", "{begin}");
    assert_eq!(begin["call"], trace.as_str(), "{begin}");
    assert_eq!(end["ok"], true, "{end}");
    let node_events = fx.node_events();
    assert_eq!(
        begins(&node_events).len(),
        before_node_begins + 1,
        "exactly one target pair on node B"
    );
    assert_eq!(
        ends(&node_events).len(),
        before_node_ends + 1,
        "exactly one target end on node B"
    );

    // One `mcp` row in the hub audit index (`audit.db`), server-derived facts only.
    let mcp_row = wait_for_mcp_row(&fx, cookie, &trace).await;
    assert_eq!(mcp_row["caller"], "client", "{mcp_row}");
    assert_eq!(
        mcp_row["device_id"], fx.node_id,
        "the row names the wire id, not the peer id"
    );
    assert_eq!(mcp_row["status"], 200, "{mcp_row}");
    assert_eq!(mcp_row["tool"], "state.get", "{mcp_row}");
    assert_eq!(mcp_row["trace"], trace.as_str(), "{mcp_row}");
    assert_eq!(
        mcp_row["token_id"],
        token_id_named(&fx, "fleet-all"),
        "the token record id, never its secret"
    );
    assert!(mcp_row["ts_ms"].as_u64().is_some(), "{mcp_row}");

    let all_rows = audit_rows(&fx, cookie).await;
    let mcp_rows: Vec<&Value> = all_rows.iter().filter(|row| row["kind"] == "mcp").collect();
    assert_eq!(mcp_rows.len(), 1, "one mcp audit row: {all_rows:?}");
    assert!(
        all_rows.iter().all(|row| row["kind"] != "denied"),
        "a successful call writes no denied row: {all_rows:?}"
    );

    // `/audit?device=B` filters to the same row and names no other machine.
    let filtered = get_entry(&fx, Some(cookie), &format!("/audit?device={}", fx.node_id)).await;
    assert_eq!(filtered.status(), 200, "{}", filtered.text());
    let filtered = filtered.json();
    let filtered_rows = filtered.as_array().expect("the filtered audit is an array");
    assert!(
        filtered_rows
            .iter()
            .any(|row| row["kind"] == "mcp" && row["trace"] == trace.as_str()),
        "the device filter includes the mcp row: {filtered}"
    );
    assert!(
        filtered_rows
            .iter()
            .all(|row| row["device_id"] == fx.node_id),
        "the device filter returns only B's rows: {filtered}"
    );

    // `/audit/day` counts the new client call; `/audit/source` and `/audit/export` show it.
    let day_after = get_entry(&fx, Some(cookie), "/audit/day").await;
    assert_eq!(day_after.status(), 200, "{}", day_after.text());
    let day_after = day_after.json();
    assert_eq!(
        day_after["client_calls"].as_u64(),
        day_before["client_calls"].as_u64().map(|calls| calls + 1),
        "the day summary counts the one new client call: before={day_before} after={day_after}"
    );
    assert_eq!(day_after["failed"], day_before["failed"], "{day_after}");
    assert_eq!(day_after["console"], day_before["console"], "{day_after}");
    assert!(
        day_after["lines_read"].as_u64() > day_before["lines_read"].as_u64(),
        "the day scan read the new row: before={day_before} after={day_after}"
    );

    let source = get_entry(&fx, Some(cookie), "/audit/source").await;
    assert_eq!(source.status(), 200, "{}", source.text());
    let source = source.json();
    assert_eq!(source["file"], "audit.db", "{source}");
    assert_eq!(source["rotations"], 0, "{source}");
    assert!(source["bytes"].as_u64().is_some_and(|bytes| bytes > 0));
    let row_ts = mcp_row["ts_ms"].as_u64().expect("the mcp row ts");
    assert!(
        source["oldest_ts_ms"]
            .as_u64()
            .is_some_and(|ts| ts <= row_ts)
            && source["newest_ts_ms"]
                .as_u64()
                .is_some_and(|ts| ts >= row_ts),
        "the source span covers the mcp row: {source}"
    );

    let to = now_ms() + 60_000;
    let export = get_entry(&fx, Some(cookie), &format!("/audit/export?from=0&to={to}")).await;
    assert_eq!(export.status(), 200, "{}", export.text());
    assert_eq!(
        export.header("content-type").as_deref(),
        Some("application/x-ndjson"),
        "the export is JSON Lines"
    );
    let export_lines: Vec<Value> = export
        .text()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("an export line is JSON"))
        .collect();
    assert!(
        export_lines
            .iter()
            .any(|row| row["kind"] == "mcp" && row["trace"] == trace.as_str()),
        "the export includes the mcp row: {export_lines:?}"
    );

    assert!(
        fx.hub_data().join("audit.db").exists(),
        "the hub audit index file exists"
    );
    assert!(
        fx.hub_data().join("entry-sessions.json").exists(),
        "the entry session store exists"
    );
    assert!(
        !fx.hub_data().join("sessions.json").exists(),
        "the old console sessions.json is never written"
    );

    // The index, not the node, answers `/audit`: stop node B and read it again.
    fx.stop_node().await;
    let after_stop = get_entry(&fx, Some(cookie), "/audit?limit=1000").await;
    assert_eq!(
        after_stop.status(),
        200,
        "GET /audit with node B stopped: {}",
        after_stop.text()
    );
    assert!(
        after_stop
            .json()
            .as_array()
            .expect("the audit list is an array")
            .iter()
            .any(|row| row["kind"] == "mcp" && row["trace"] == trace.as_str()),
        "the audit index still holds the row after node B stopped"
    );
    let filtered_after_stop =
        get_entry(&fx, Some(cookie), &format!("/audit?device={}", fx.node_id)).await;
    assert_eq!(filtered_after_stop.status(), 200);
    assert!(
        filtered_after_stop
            .json()
            .as_array()
            .expect("the filtered audit is an array")
            .iter()
            .any(|row| row["kind"] == "mcp" && row["trace"] == trace.as_str()),
        "the device-filtered audit still answers from the index"
    );
}

// ---------------------------------------------------------------------------------------------
// 2. Remote /journal/read: one ingress, one target pair, zero journal rows
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn remote_journal_reads_dial_once_write_one_ingress_and_one_target_pair_and_no_journal_rows()
{
    let fx = Fixture::start().await;
    let signed = fx.sign_in_with_login_code().await;
    let cookie = signed.cookie.as_str();

    // Snapshot node B's own journal: the read must relay it and add no row.
    let journal_before = node_journal(&fx, 10).await;
    assert_eq!(
        journal_before["journal"], true,
        "node B has its own journal: {journal_before}"
    );
    let rows_before = journal_before["rows"]
        .as_array()
        .expect("the snapshot rows");
    assert!(
        !rows_before.is_empty(),
        "node B's journal holds its boot row: {journal_before}"
    );

    let audit_before = audit_rows(&fx, cookie).await;
    let mcp_before = audit_before
        .iter()
        .filter(|row| row["kind"] == "mcp")
        .count();
    let before_ingress = ingress_rows(&fx.hub_events()).len();
    let before_hub_begins = begins(&fx.hub_events()).len();
    let before_hub_ends = ends(&fx.hub_events()).len();
    let before_node_begins = begins(&fx.node_events()).len();
    let before_node_ends = ends(&fx.node_events()).len();

    let answer = get_entry(
        &fx,
        Some(cookie),
        &format!("/journal/read?device={}&limit=10", fx.node_id),
    )
    .await;
    assert_eq!(
        answer.status(),
        200,
        "GET /journal/read?device=B: {}",
        answer.text()
    );
    let view = answer.json();
    assert_eq!(
        view["device"], fx.node_id,
        "the canonical device id: {view}"
    );
    assert_eq!(view["journal"], true, "{view}");
    assert_eq!(view["unknown"], false, "{view}");
    assert!(view.get("reason").is_none(), "{view}");
    assert_eq!(
        view["oldest_seq"], journal_before["oldest_seq"],
        "the view relays the target's retained window: {view}"
    );
    assert_eq!(
        view["last_seq"], journal_before["last_seq"],
        "the view relays the target's newest seq: {view}"
    );
    let relayed_rows = view["rows"].as_array().expect("the relayed rows");
    assert_eq!(
        relayed_rows.len(),
        rows_before.len(),
        "the relayed page is the node's own page: {view}"
    );
    assert!(
        relayed_rows
            .iter()
            .any(|row| row["type"] == "device.started"),
        "the relayed rows are node B's own journal: {view}"
    );

    // One ingress row: route journal.read, target B peer, status 200, bytes = body length.
    let ingress = next_ingress(&fx, before_ingress).await;
    let trace = ingress["trace"]
        .as_str()
        .unwrap_or_else(|| panic!("the ingress trace is a string: {ingress}"))
        .to_owned();
    assert_eq!(trace.len(), 32, "the trace is a 32-hex join key");
    let hub_events = fx.hub_events();
    let row = single_ingress(&hub_events, &trace, "journal.read", &fx.node_id, 200);
    assert_eq!(
        row["bytes"].as_u64(),
        Some(answer.body.len() as u64),
        "the ingress row's bytes equal the response body length"
    );
    assert_eq!(
        begins(&hub_events).len(),
        before_hub_begins,
        "a remote read writes no hub target pair"
    );
    assert_eq!(
        ends(&hub_events).len(),
        before_hub_ends,
        "a remote read writes no hub target end"
    );

    // One target pair at node B: tool journal.read, peer = hub id, allow, matching end.
    let (begin, end) = wait_node_pair(&fx, &trace, Some(&fx.hub_id)).await;
    assert_eq!(begin["decision"], "allow", "{begin}");
    assert_eq!(
        begin["tool"], "journal.read",
        "the target's internal unary route spelling: {begin}"
    );
    assert_eq!(begin["call"], trace.as_str(), "{begin}");
    assert_eq!(end["ok"], true, "{end}");
    let node_events = fx.node_events();
    assert_eq!(
        begins(&node_events).len(),
        before_node_begins + 1,
        "exactly one target pair for one read"
    );
    assert_eq!(
        ends(&node_events).len(),
        before_node_ends + 1,
        "exactly one target end for one read"
    );

    // Zero new journal rows at node B; no MCP dispatch row (`call.*`) was written either.
    let journal_after = node_journal(&fx, 10).await;
    assert_eq!(
        journal_after["last_seq"], journal_before["last_seq"],
        "a remote read wrote no journal row at node B: before={journal_before} after={journal_after}"
    );
    assert_eq!(
        journal_after["oldest_seq"], journal_before["oldest_seq"],
        "the retained window did not move: {journal_after}"
    );
    assert_eq!(
        journal_after["rows"], journal_before["rows"],
        "node B's journal rows are unchanged"
    );
    assert!(
        journal_after["rows"]
            .as_array()
            .expect("the rows")
            .iter()
            .all(|row| !row["type"].as_str().unwrap_or("").starts_with("call.")),
        "the read ran no MCP dispatch: {journal_after}"
    );

    // No hub audit mcp row (and no new audit row at all) for the read.
    let audit_after = audit_rows(&fx, cookie).await;
    assert_eq!(
        audit_after.len(),
        audit_before.len(),
        "a J read writes no hub audit row: before={audit_before:?} after={audit_after:?}"
    );
    assert_eq!(
        audit_after
            .iter()
            .filter(|row| row["kind"] == "mcp")
            .count(),
        mcp_before
    );
    assert!(
        audit_after.iter().all(|row| row["trace"] != trace.as_str()),
        "no audit row joins the read trace"
    );
}

// ---------------------------------------------------------------------------------------------
// 3. /journal/day and /audit/join: one ingress + one pair each, zero journal rows, refusals
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn remote_journal_day_and_audit_join_write_one_ingress_and_one_pair_each() {
    let fx = Fixture::start().await;
    let signed = fx.sign_in_with_login_code().await;
    let cookie = signed.cookie.as_str();

    // One real aggregate call first: its trace is a row node B's journal really holds, so
    // /audit/join can positively join it below.
    let before_call_ingress = ingress_rows(&fx.hub_events()).len();
    let call_body = tools_call(1, "state.get", json!({ "device": fx.node_id }));
    let call_response = fx
        .mcp(
            "/mcp/all",
            Some(&fx.fleet_token),
            &[],
            call_body.to_string(),
        )
        .await;
    assert_eq!(call_response.status(), 200, "{}", call_response.text());
    assert_state_ok(&call_response);
    let call_ingress = next_ingress(&fx, before_call_ingress).await;
    let call_trace = call_ingress["trace"]
        .as_str()
        .unwrap_or_else(|| panic!("the call trace is a string: {call_ingress}"))
        .to_owned();
    let _ = wait_node_pair(&fx, &call_trace, Some(&fx.hub_id)).await;
    let _ = wait_for_mcp_row(&fx, cookie, &call_trace).await;

    // Wait until the target's journal carries the call's outcome row (`call.finished`).
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let snapshot = node_journal(&fx, 50).await;
        let held = snapshot["rows"]
            .as_array()
            .expect("the rows")
            .iter()
            .any(|row| row["trace"] == call_trace.as_str() && row["type"] == "call.finished");
        if held {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "node B's journal never held the call trace {call_trace}: {snapshot}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let journal_before = node_journal(&fx, 200).await;
    let audit_before = audit_rows(&fx, cookie).await;
    let mcp_rows_before = audit_before
        .iter()
        .filter(|row| row["kind"] == "mcp")
        .count();

    // --- /journal/day: one journal.day ingress + one journal.day target pair, zero journal rows.
    let before_day_ingress = ingress_rows(&fx.hub_events()).len();
    let before_day_begins = begins(&fx.hub_events()).len();
    let before_day_ends = ends(&fx.hub_events()).len();
    let node_begins_before_day = begins(&fx.node_events()).len();
    let node_ends_before_day = ends(&fx.node_events()).len();
    let now = now_ms();
    let from = now.saturating_sub(3_600_000);
    let to = now + 3_600_000;
    let day_answer = get_entry(
        &fx,
        Some(cookie),
        &format!("/journal/day?device={}&from={from}&to={to}", fx.node_id),
    )
    .await;
    assert_eq!(
        day_answer.status(),
        200,
        "GET /journal/day?device=B: {}",
        day_answer.text()
    );
    let day = day_answer.json();
    assert_eq!(day["device"], fx.node_id, "{day}");
    assert_eq!(day["journal"], true, "{day}");
    assert_eq!(day["unknown"], false, "{day}");
    assert_eq!(day["day_start_ms"], from, "{day}");
    assert_eq!(day["day_end_ms"], to, "{day}");
    assert!(
        day["calls"].is_object(),
        "the day view carries the door counts: {day}"
    );
    assert!(day["last_seq"].as_u64().is_some(), "{day}");

    let day_ingress = next_ingress(&fx, before_day_ingress).await;
    let day_trace = day_ingress["trace"]
        .as_str()
        .unwrap_or_else(|| panic!("the day ingress trace is a string: {day_ingress}"))
        .to_owned();
    let hub_events = fx.hub_events();
    let day_row = single_ingress(&hub_events, &day_trace, "journal.day", &fx.node_id, 200);
    assert_eq!(
        day_row["bytes"].as_u64(),
        Some(day_answer.body.len() as u64),
        "the day ingress row's bytes equal the response body length"
    );
    assert_eq!(
        begins(&hub_events).len(),
        before_day_begins,
        "a remote /journal/day writes no hub target pair"
    );
    assert_eq!(ends(&hub_events).len(), before_day_ends);
    let (day_begin, day_end) = wait_node_pair(&fx, &day_trace, Some(&fx.hub_id)).await;
    assert_eq!(day_begin["decision"], "allow", "{day_begin}");
    assert_eq!(day_begin["tool"], "journal.day", "{day_begin}");
    assert_eq!(day_begin["call"], day_trace.as_str(), "{day_begin}");
    assert_eq!(day_end["ok"], true, "{day_end}");
    let node_events = fx.node_events();
    assert_eq!(begins(&node_events).len(), node_begins_before_day + 1);
    assert_eq!(ends(&node_events).len(), node_ends_before_day + 1);

    // --- /audit/join: one audit.join ingress (`journal.get` at the target), one target pair.
    let before_join_ingress = ingress_rows(&fx.hub_events()).len();
    let before_join_begins = begins(&fx.hub_events()).len();
    let before_join_ends = ends(&fx.hub_events()).len();
    let node_begins_before_join = begins(&fx.node_events()).len();
    let node_ends_before_join = ends(&fx.node_events()).len();
    let join_answer = get_entry(
        &fx,
        Some(cookie),
        &format!("/audit/join?device={}&traces={call_trace}", fx.node_id),
    )
    .await;
    assert_eq!(
        join_answer.status(),
        200,
        "GET /audit/join?device=B: {}",
        join_answer.text()
    );
    let join = join_answer.json();
    assert_eq!(join["device"], fx.node_id, "{join}");
    assert_eq!(join["asked"], 1, "{join}");
    assert_eq!(
        join["joined"],
        json!([call_trace]),
        "the target's journal holds the call trace: {join}"
    );
    assert_eq!(join["missing"], json!([]), "{join}");
    assert_eq!(join["journal"], true, "{join}");
    assert_eq!(join["bounded"], false, "{join}");
    assert_eq!(join["unknown"], false, "{join}");

    let join_ingress = next_ingress(&fx, before_join_ingress).await;
    let join_trace = join_ingress["trace"]
        .as_str()
        .unwrap_or_else(|| panic!("the join ingress trace is a string: {join_ingress}"))
        .to_owned();
    assert_ne!(join_trace, day_trace, "each read mints its own trace");
    let hub_events = fx.hub_events();
    let join_row = single_ingress(&hub_events, &join_trace, "audit.join", &fx.node_id, 200);
    assert_eq!(
        join_row["bytes"].as_u64(),
        Some(join_answer.body.len() as u64),
        "the join ingress row's bytes equal the response body length"
    );
    assert_eq!(
        begins(&hub_events).len(),
        before_join_begins,
        "a remote /audit/join writes no hub target pair"
    );
    assert_eq!(ends(&hub_events).len(), before_join_ends);
    let (join_begin, join_end) = wait_node_pair(&fx, &join_trace, Some(&fx.hub_id)).await;
    assert_eq!(join_begin["decision"], "allow", "{join_begin}");
    assert_eq!(
        join_begin["tool"], "journal.get",
        "the join's target tool is journal.get: {join_begin}"
    );
    assert_eq!(join_begin["call"], join_trace.as_str(), "{join_begin}");
    assert_eq!(join_end["ok"], true, "{join_end}");
    let node_events = fx.node_events();
    assert_eq!(
        begins(&node_events).len(),
        node_begins_before_join + 1,
        "exactly one target pair for the join"
    );
    assert_eq!(ends(&node_events).len(), node_ends_before_join + 1);

    // Neither read wrote a journal row at B or an audit mcp row at the hub.
    let journal_after = node_journal(&fx, 200).await;
    assert_eq!(
        journal_after["last_seq"], journal_before["last_seq"],
        "neither read wrote a node journal row: before={journal_before} after={journal_after}"
    );
    assert_eq!(
        journal_after["rows"], journal_before["rows"],
        "node B's journal rows are unchanged"
    );
    let audit_after = audit_rows(&fx, cookie).await;
    assert_eq!(
        audit_after.len(),
        audit_before.len(),
        "the reads write no hub audit row: before={audit_before:?} after={audit_after:?}"
    );
    assert_eq!(
        audit_after
            .iter()
            .filter(|row| row["kind"] == "mcp")
            .count(),
        mcp_rows_before
    );
    assert!(
        audit_after
            .iter()
            .all(|row| row["trace"] != day_trace.as_str() && row["trace"] != join_trace.as_str()),
        "no audit row joins either read trace"
    );

    // --- Query refusals are closed 400s, before any dial/row.
    let before_refusal_ingress = ingress_rows(&fx.hub_events()).len();
    let before_refusal_hub_begins = begins(&fx.hub_events()).len();
    let before_refusal_node_begins = begins(&fx.node_events()).len();
    let before_refusal_node_ends = ends(&fx.node_events()).len();
    let before_refusal_audit = audit_rows(&fx, cookie).await.len();
    let refusals: Vec<(String, &str)> = vec![
        ("/journal/read".to_owned(), "device_required"),
        ("/journal/day?from=0&to=1".to_owned(), "device_required"),
        ("/audit/join?traces=a".to_owned(), "device_required"),
        (
            format!("/journal/read?device={}&limit=0", fx.node_id),
            "invalid_limit",
        ),
        (
            format!("/journal/read?device={}&limit=201", fx.node_id),
            "invalid_limit",
        ),
        (
            format!("/journal/read?device={}&limit=x", fx.node_id),
            "invalid_limit",
        ),
        (
            format!("/journal/read?device={}&before=0", fx.node_id),
            "invalid_before",
        ),
        (
            format!("/journal/read?device={}&before=x", fx.node_id),
            "invalid_before",
        ),
        (
            format!("/journal/day?device={}&to=2", fx.node_id),
            "invalid_day_from",
        ),
        (
            format!("/journal/day?device={}&from=2", fx.node_id),
            "invalid_day_to",
        ),
        (
            format!("/journal/day?device={}&from=2&to=2", fx.node_id),
            "invalid_day_range",
        ),
        (
            format!("/audit/join?device={}", fx.node_id),
            "invalid_traces",
        ),
        (
            format!("/audit/join?device={}&traces=", fx.node_id),
            "invalid_traces",
        ),
        (
            format!("/audit/join?device={}&traces=a,,b", fx.node_id),
            "invalid_traces",
        ),
    ];
    for (path, code) in &refusals {
        let answer = get_entry(&fx, Some(cookie), path).await;
        assert_eq!(answer.status(), 400, "{path}: {}", answer.text());
        let body = answer.json();
        assert_eq!(body["error"], *code, "{path}: {body}");
        assert!(
            body.get("unknown").is_none(),
            "a query refusal is a closed 400, not an unknown view: {path}: {body}"
        );
    }
    settle().await;
    assert_eq!(
        ingress_rows(&fx.hub_events()).len(),
        before_refusal_ingress,
        "query refusals write no ingress row"
    );
    assert_eq!(
        begins(&fx.hub_events()).len(),
        before_refusal_hub_begins,
        "query refusals write no hub target pair"
    );
    assert_eq!(
        begins(&fx.node_events()).len(),
        before_refusal_node_begins,
        "query refusals dial nothing"
    );
    assert_eq!(ends(&fx.node_events()).len(), before_refusal_node_ends);
    assert_eq!(
        audit_rows(&fx, cookie).await.len(),
        before_refusal_audit,
        "query refusals write no audit row"
    );
}

// ---------------------------------------------------------------------------------------------
// 4. Self reads: in-process, zero ingress/target/audit rows
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn self_journal_reads_run_in_process_with_zero_rows() {
    let fx = Fixture::start().await;
    let signed = fx.sign_in_with_login_code().await;
    let cookie = signed.cookie.as_str();

    // The hub's own local journal window: a self read relays the same in-process bus.
    let hub_journal_before = hub_local_journal(&fx, 10).await;
    assert_eq!(
        hub_journal_before["journal"], true,
        "the hub has its own journal: {hub_journal_before}"
    );
    let hub_rows_before = hub_journal_before["rows"]
        .as_array()
        .expect("the hub snapshot rows");
    assert!(
        !hub_rows_before.is_empty(),
        "the hub's journal holds its boot row: {hub_journal_before}"
    );

    let before_ingress = ingress_rows(&fx.hub_events()).len();
    let before_begins = begins(&fx.hub_events()).len();
    let before_ends = ends(&fx.hub_events()).len();
    let node_before = fx.node_events();
    let audit_before = audit_rows(&fx, cookie).await.len();

    // `/journal/read?device=A` (the hub's own id): 200, in-process, zero rows.
    let read = get_entry(
        &fx,
        Some(cookie),
        &format!("/journal/read?device={}&limit=10", fx.hub_id),
    )
    .await;
    assert_eq!(read.status(), 200, "self /journal/read: {}", read.text());
    let read = read.json();
    assert_eq!(read["device"], fx.hub_id, "{read}");
    assert_eq!(read["journal"], true, "{read}");
    assert_eq!(read["unknown"], false, "{read}");
    assert!(read.get("reason").is_none(), "{read}");
    assert_eq!(
        read["oldest_seq"], hub_journal_before["oldest_seq"],
        "the self read relays the hub's own window: {read}"
    );
    assert_eq!(
        read["last_seq"], hub_journal_before["last_seq"],
        "the self read relays the hub's own newest seq: {read}"
    );
    let rows = read["rows"].as_array().expect("the self-read rows");
    assert_eq!(
        rows.len(),
        hub_rows_before.len(),
        "the self read relays the hub's own page: {read}"
    );
    assert!(
        rows.iter().any(|row| row["type"] == "device.started"),
        "the hub's own journal rows are relayed: {read}"
    );

    // `/journal/day?device=A`: 200, in-process.
    let now = now_ms();
    let from = now.saturating_sub(3_600_000);
    let to = now + 3_600_000;
    let day = get_entry(
        &fx,
        Some(cookie),
        &format!("/journal/day?device={}&from={from}&to={to}", fx.hub_id),
    )
    .await;
    assert_eq!(day.status(), 200, "self /journal/day: {}", day.text());
    let day = day.json();
    assert_eq!(day["device"], fx.hub_id, "{day}");
    assert_eq!(day["journal"], true, "{day}");
    assert_eq!(day["unknown"], false, "{day}");
    assert!(day["calls"].is_object(), "{day}");

    // `/audit/join?device=A`: 200, in-process; an unknown trace is missing, never dialed.
    let join = get_entry(
        &fx,
        Some(cookie),
        &format!("/audit/join?device={}&traces=call-self-missing", fx.hub_id),
    )
    .await;
    assert_eq!(join.status(), 200, "self /audit/join: {}", join.text());
    let join = join.json();
    assert_eq!(join["device"], fx.hub_id, "{join}");
    assert_eq!(join["asked"], 1, "{join}");
    assert_eq!(join["joined"], json!([]), "{join}");
    assert_eq!(join["missing"], json!(["call-self-missing"]), "{join}");
    assert_eq!(join["journal"], true, "{join}");
    assert_eq!(join["bounded"], false, "{join}");
    assert_eq!(join["unknown"], false, "{join}");

    // Zero new entry_route rows and zero target begins/ends at the hub; node B untouched.
    settle().await;
    let hub_events = fx.hub_events();
    assert_eq!(
        ingress_rows(&hub_events).len(),
        before_ingress,
        "self reads write zero ingress rows: {hub_events:?}"
    );
    assert_eq!(
        begins(&hub_events).len(),
        before_begins,
        "self reads write zero hub target pairs: {hub_events:?}"
    );
    assert_eq!(
        ends(&hub_events).len(),
        before_ends,
        "self reads write zero hub target ends: {hub_events:?}"
    );
    assert_eq!(
        fx.node_events(),
        node_before,
        "self reads never reach node B"
    );
    assert_eq!(
        audit_rows(&fx, cookie).await.len(),
        audit_before,
        "self reads write no hub audit row"
    );

    let hub_journal_after = hub_local_journal(&fx, 10).await;
    assert_eq!(
        hub_journal_after["last_seq"], hub_journal_before["last_seq"],
        "self reads write no journal row: before={hub_journal_before} after={hub_journal_after}"
    );
    assert_eq!(
        hub_journal_after["rows"], hub_journal_before["rows"],
        "the hub's journal rows are unchanged"
    );
}

// ---------------------------------------------------------------------------------------------
// 5. Removed / unknown / malformed devices: one byte-identical 404, zero rows
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn removed_and_unknown_and_malformed_devices_share_one_404_with_zero_rows() {
    let fx = Fixture::start().await;
    let signed = fx.sign_in_with_login_code().await;
    let cookie = signed.cookie.as_str();

    let before_ingress = ingress_rows(&fx.hub_events()).len();
    let before_hub_begins = begins(&fx.hub_events()).len();
    let before_hub_ends = ends(&fx.hub_events()).len();
    let before_node_begins = begins(&fx.node_events()).len();
    let before_node_ends = ends(&fx.node_events()).len();
    let before_audit = audit_rows(&fx, cookie).await.len();

    // The ghost's row was registered and removed; the second id was never minted; the third is
    // malformed. Every one of them gets the identical anti-oracle 404 on every J read.
    let unknown = "ef".repeat(32);
    let presented = [
        fx.ghost_id.clone(),
        unknown.clone(),
        "not-a-device-id".to_owned(),
    ];
    let mut bodies: Vec<(String, Vec<u8>)> = Vec::new();
    for id in &presented {
        for path in [
            format!("/journal/read?device={id}"),
            format!("/journal/day?device={id}&from=0&to=1"),
            format!("/audit/join?device={id}&traces=a"),
            format!("/audit/join?device={id}"),
        ] {
            let answer = get_entry(&fx, Some(cookie), &path).await;
            assert_eq!(answer.status(), 404, "{path}: {}", answer.text());
            let body = answer.json();
            assert_eq!(body["error"], "unknown_device", "{path}: {body}");
            assert!(
                !answer.text().contains(id.as_str()),
                "the 404 never echoes the presented id: {path}"
            );
            bodies.push((path, answer.body.clone()));
        }
    }
    let first = &bodies[0].1;
    for (path, body) in &bodies {
        assert_eq!(
            body, first,
            "every removed/unknown/malformed device 404 is byte-identical: {path}"
        );
    }

    // Missing `device`: the 400 `device_required` before any query validation, on all three reads.
    for path in [
        "/journal/read",
        "/journal/read?limit=10",
        "/journal/day?from=0&to=1",
        "/audit/join?traces=a",
    ] {
        let answer = get_entry(&fx, Some(cookie), path).await;
        assert_eq!(answer.status(), 400, "{path}: {}", answer.text());
        let body = answer.json();
        assert_eq!(body["error"], "device_required", "{path}: {body}");
    }

    // A miss resolves locally: no ingress row, no dial, no target pair, no audit row.
    settle().await;
    assert_eq!(
        ingress_rows(&fx.hub_events()).len(),
        before_ingress,
        "a miss dials nothing and writes no ingress row"
    );
    assert_eq!(
        begins(&fx.hub_events()).len(),
        before_hub_begins,
        "a miss writes no hub target pair"
    );
    assert_eq!(ends(&fx.hub_events()).len(), before_hub_ends);
    assert_eq!(
        begins(&fx.node_events()).len(),
        before_node_begins,
        "a miss writes no node target pair"
    );
    assert_eq!(ends(&fx.node_events()).len(), before_node_ends);
    assert_eq!(
        audit_rows(&fx, cookie).await.len(),
        before_audit,
        "a miss writes no hub audit row"
    );
}

// ---------------------------------------------------------------------------------------------
// 6. Stopped node B under unknown presence: closed 503/504 + one ingress row
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn an_unreachable_node_under_unknown_presence_fails_closed_with_one_ingress_row() {
    let mut fx = Fixture::start().await;
    let signed = fx.sign_in_with_login_code().await;
    let cookie = signed.cookie.as_str();

    let before_ingress = ingress_rows(&fx.hub_events()).len();
    let before_hub_begins = begins(&fx.hub_events()).len();
    let before_hub_ends = ends(&fx.hub_events()).len();
    let before_node_begins = begins(&fx.node_events()).len();
    let before_node_ends = ends(&fx.node_events()).len();
    let audit_before = audit_rows(&fx, cookie).await;

    // Stop node B for real; the hub, broker and relay stay up. Production presence stays the
    // default `Unknown` (no injected Offline), so the read attempts the real dial.
    fx.stop_node().await;

    // A dial that cannot be answered may wait for the mesh answer timeout; give the request
    // more than the fixture's default client timeout so the closed answer is observed.
    let patient = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .expect("the patient HTTP client builds");
    let answer = get_url(
        &patient,
        &fx.entry(&format!("/journal/read?device={}", fx.node_id)),
        Some(cookie),
    )
    .await;
    let status = answer.status();
    assert!(
        status == 503 || status == 504,
        "a stopped node fails closed as 503/504: {status} {}",
        answer.text()
    );
    let body = answer.json();
    assert!(
        body.get("unknown").is_none(),
        "a dial failure is a closed error, never an `unknown` view: {body}"
    );
    match status {
        503 => assert_eq!(
            body["error"], "device not connected",
            "transport failure maps to the closed 503: {body}"
        ),
        504 => assert_eq!(
            body["error"], "device timeout",
            "an unanswered dial maps to the closed 504: {body}"
        ),
        _ => unreachable!("status is 503 or 504"),
    }
    eprintln!(
        "C5c6 stopped-node /journal/read: status={status} error={}",
        body["error"]
    );

    // Exactly one ingress row, target B, status = the HTTP answer, zero bytes, 32-hex trace.
    let ingress = next_ingress(&fx, before_ingress).await;
    let trace = ingress["trace"]
        .as_str()
        .unwrap_or_else(|| panic!("the ingress trace is a string: {ingress}"))
        .to_owned();
    assert_eq!(trace.len(), 32, "a 32-hex trace");
    let hub_events = fx.hub_events();
    let row = single_ingress(&hub_events, &trace, "journal.read", &fx.node_id, status);
    assert_eq!(
        row["bytes"].as_u64(),
        Some(0),
        "a closed dial failure records zero answer bytes: {row}"
    );
    assert_eq!(
        begins(&hub_events).len(),
        before_hub_begins,
        "a failed dial writes no hub target pair"
    );
    assert_eq!(ends(&hub_events).len(), before_hub_ends);
    assert!(begin_for_trace(&hub_events, &trace).is_empty());

    // Zero target pair at the stopped node and zero hub mcp rows; `/audit` stays 200 with no new row.
    settle().await;
    assert_eq!(
        begins(&fx.node_events()).len(),
        before_node_begins,
        "the stopped node wrote no begin"
    );
    assert_eq!(
        ends(&fx.node_events()).len(),
        before_node_ends,
        "the stopped node wrote no end"
    );
    let audit_after = audit_rows(&fx, cookie).await;
    assert_eq!(
        audit_after.len(),
        audit_before.len(),
        "an unreachable read writes no hub audit row: before={audit_before:?} after={audit_after:?}"
    );
    assert_eq!(
        audit_after
            .iter()
            .filter(|row| row["kind"] == "mcp")
            .count(),
        0,
        "an unreachable read writes no mcp audit row"
    );
    assert!(
        audit_after.iter().all(|row| row["trace"] != trace.as_str()),
        "no audit row joins the failed read trace"
    );

    let audit = get_entry(&fx, Some(cookie), "/audit?limit=1000").await;
    assert_eq!(
        audit.status(),
        200,
        "GET /audit with node B stopped: {}",
        audit.text()
    );
    assert!(audit.json().is_array());
}

// ---------------------------------------------------------------------------------------------
// 7. R2: ownership-only journal reads survive a strict call-policy refusal
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn ownership_only_journal_reads_survive_a_strict_call_policy_refusal() {
    let fx = Fixture::start().await;
    let signed = fx.sign_in_with_login_code().await;
    let cookie = signed.cookie.as_str();

    // Baseline: the fixture workspace starts open.
    let workspace_before = get_entry(&fx, Some(cookie), "/workspace").await;
    assert_eq!(
        workspace_before.status(),
        200,
        "GET /workspace: {}",
        workspace_before.text()
    );
    assert_eq!(
        workspace_before.json()["policy"],
        "open",
        "the fixture workspace starts open: {}",
        workspace_before.text()
    );

    // Flip the workspace to strict through the public `POST /workspace/policy` route with the
    // real login cookie and this entry's loopback Origin (the page's own same-origin write).
    let strict = set_workspace_policy(&fx, cookie, "strict").await;
    assert_eq!(
        strict["policy"], "strict",
        "the workspace is strict: {strict}"
    );
    let workspace_strict = get_entry(&fx, Some(cookie), "/workspace").await;
    assert_eq!(workspace_strict.status(), 200);
    assert_eq!(workspace_strict.json()["policy"], "strict");

    // The call policy now refuses `/mcp/all` to B before any ingress row or dial.
    let before_ingress = ingress_rows(&fx.hub_events()).len();
    let before_hub_begins = begins(&fx.hub_events()).len();
    let before_hub_ends = ends(&fx.hub_events()).len();
    let before_node_begins = begins(&fx.node_events()).len();
    let before_node_ends = ends(&fx.node_events()).len();
    let audit_before = audit_rows(&fx, cookie).await;
    let denied_before = audit_before
        .iter()
        .filter(|row| row["kind"] == "denied")
        .count();

    let body = tools_call(1, "state.get", json!({ "device": fx.node_id }));
    let refused = fx
        .mcp("/mcp/all", Some(&fx.fleet_token), &[], body.to_string())
        .await;
    assert_eq!(
        refused.status(),
        403,
        "the strict policy refuses the aggregate call to B: {}",
        refused.text()
    );
    let refused_body = refused.json();
    assert_eq!(
        refused_body["error"]["code"], -32001,
        "the closed policy-refusal JSON-RPC code: {refused_body}"
    );
    let message = refused_body["error"]["message"]
        .as_str()
        .unwrap_or_default();
    assert!(
        message.contains("workspace") && message.contains("policy"),
        "the refusal names the workspace policy rule: {refused_body}"
    );
    assert_eq!(
        refused_body["error"]["data"]["device"], fx.node_id,
        "the refusal names the resolved device: {refused_body}"
    );
    settle().await;
    let hub_events = fx.hub_events();
    assert_eq!(
        ingress_rows(&hub_events).len(),
        before_ingress,
        "a call-policy refusal writes no ingress row: {hub_events:?}"
    );
    assert_eq!(
        begins(&hub_events).len(),
        before_hub_begins,
        "a call-policy refusal writes no hub target pair"
    );
    assert_eq!(ends(&hub_events).len(), before_hub_ends);
    let node_events = fx.node_events();
    assert_eq!(
        begins(&node_events).len(),
        before_node_begins,
        "a call-policy refusal dials nothing"
    );
    assert_eq!(ends(&node_events).len(), before_node_ends);

    // The refusal is audited once as a `denied` row in the hub index (`workspace_policy_denied`).
    let denied_row = wait_for_denied_row(&fx, cookie, "workspace_policy_denied").await;
    assert_eq!(denied_row["status"], 403, "{denied_row}");
    assert_eq!(denied_row["token_id"], token_id_named(&fx, "fleet-all"));
    let audit_after_refusal = audit_rows(&fx, cookie).await;
    assert_eq!(
        audit_after_refusal
            .iter()
            .filter(|row| row["kind"] == "denied")
            .count(),
        denied_before + 1,
        "the refusal wrote exactly one denied row: {audit_after_refusal:?}"
    );

    // Ownership-only contrast: `/journal/read?device=B` still answers 200 on the strict workspace,
    // with one ingress row and one target pair — the read never runs the call policy.
    let node_journal_before = node_journal(&fx, 50).await;
    let before_read_ingress = ingress_rows(&fx.hub_events()).len();
    let before_read_hub_begins = begins(&fx.hub_events()).len();
    let before_read_node_begins = begins(&fx.node_events()).len();
    let before_read_node_ends = ends(&fx.node_events()).len();
    let read = get_entry(
        &fx,
        Some(cookie),
        &format!("/journal/read?device={}&limit=10", fx.node_id),
    )
    .await;
    assert_eq!(
        read.status(),
        200,
        "the strict policy still allows the ownership-only journal read: {}",
        read.text()
    );
    let view = read.json();
    assert_eq!(view["device"], fx.node_id, "{view}");
    assert_eq!(view["journal"], true, "{view}");
    assert_eq!(view["unknown"], false, "{view}");
    assert!(view.get("reason").is_none(), "{view}");
    assert!(
        !read.text().contains("workspace_policy_denied") && !read.text().contains("policy"),
        "no policy refusal leaks into the ownership-only read: {}",
        read.text()
    );
    let relayed_rows = view["rows"].as_array().expect("the relayed rows");
    assert!(
        relayed_rows
            .iter()
            .any(|row| row["type"] == "device.started"),
        "the strict workspace still relays node B's journal: {view}"
    );

    let ingress = next_ingress(&fx, before_read_ingress).await;
    let trace = ingress["trace"]
        .as_str()
        .unwrap_or_else(|| panic!("the read ingress trace is a string: {ingress}"))
        .to_owned();
    let hub_events = fx.hub_events();
    let row = single_ingress(&hub_events, &trace, "journal.read", &fx.node_id, 200);
    assert_eq!(
        row["bytes"].as_u64(),
        Some(read.body.len() as u64),
        "the ingress row's bytes equal the response body length"
    );
    assert_eq!(
        begins(&hub_events).len(),
        before_read_hub_begins,
        "the ownership-only read writes no hub target pair"
    );
    let (begin, end) = wait_node_pair(&fx, &trace, Some(&fx.hub_id)).await;
    assert_eq!(begin["decision"], "allow", "{begin}");
    assert_eq!(begin["tool"], "journal.read", "{begin}");
    assert_eq!(end["ok"], true, "{end}");
    let node_events = fx.node_events();
    assert_eq!(
        begins(&node_events).len(),
        before_read_node_begins + 1,
        "exactly one target pair for the read"
    );
    assert_eq!(ends(&node_events).len(), before_read_node_ends + 1);

    // The read wrote no journal row at B and no `mcp` row in the hub index (the strict refusal
    // left only its `denied` row; the read joins no audit row).
    let node_journal_after = node_journal(&fx, 50).await;
    assert_eq!(
        node_journal_after["last_seq"], node_journal_before["last_seq"],
        "the read wrote no journal row at B"
    );
    assert_eq!(node_journal_after["rows"], node_journal_before["rows"]);
    let audit_after_read = audit_rows(&fx, cookie).await;
    assert_eq!(
        audit_after_read
            .iter()
            .filter(|row| row["kind"] == "mcp")
            .count(),
        0,
        "the strict policy refused the only mcp call: {audit_after_read:?}"
    );
    assert!(
        audit_after_read
            .iter()
            .all(|row| row["trace"] != trace.as_str()),
        "the read joins no audit row"
    );

    // Restore the workspace profile open (policy changes persist; keep the fixture tidy).
    let restored = set_workspace_policy(&fx, cookie, "open").await;
    assert_eq!(
        restored["policy"], "open",
        "the workspace policy is restored to open: {restored}"
    );
}

// ---------------------------------------------------------------------------------------------
// 8. No console process, console link flag, channel request or sessions.json
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn no_console_process_or_channel_serves_the_two_device_fixture() {
    let fx = Fixture::start().await;

    // 1. Process table: descendants of this test process only, so other lanes' processes are
    //    not mistaken for this fixture's. Cargo runs this target's tests in parallel by default,
    //    so other `Fixture`s in this same test binary are also descendants; scope the table to
    //    this fixture by its own temp root, which every launched device names in `--install`/
    //    `--data`. The fixture runs exactly the hub and node real binaries.
    let descendants = descendants_of(std::process::id());
    let fixture_root = fx.root().to_string_lossy().into_owned();
    let fixture_processes: Vec<&ProcessRow> = descendants
        .iter()
        .filter(|process| process.args.join(" ").contains(&fixture_root))
        .collect();
    assert!(
        !fixture_processes.is_empty(),
        "the fixture's own processes are in the descendant table: {descendants:?}"
    );
    let console_like: Vec<&ProcessRow> = fixture_processes
        .iter()
        .copied()
        .filter(|process| {
            process.argv0.contains("summrise-console")
                || process
                    .args
                    .iter()
                    .any(|arg| arg.contains("summrise-console"))
        })
        .collect();
    assert!(
        console_like.is_empty(),
        "no console process in the fixture tree: {console_like:?}"
    );
    let devices: Vec<&ProcessRow> = fixture_processes
        .iter()
        .copied()
        .filter(|process| {
            process.argv0.ends_with("summrise-device")
                || process
                    .args
                    .first()
                    .is_some_and(|arg| arg.ends_with("summrise-device"))
        })
        .collect();
    assert_eq!(
        devices.len(),
        2,
        "the fixture runs exactly the hub and node device binaries: {descendants:?}"
    );
    for process in &fixture_processes {
        let command_line = process.args.join(" ");
        assert!(
            !command_line.contains("--console-url")
                && !command_line.contains("--console-token-file"),
            "no fixture process carries a console link flag: {process:?}"
        );
    }
    for device in &devices {
        assert!(
            device.args.iter().any(|arg| arg == "--mesh-broker"),
            "both fixture devices are mesh-linked, not console-linked: {device:?}"
        );
    }

    // 2. No console channel or door was opened: no `devices.channel` ingress row exists, and the
    //    hub's role names no console link.
    let hub_events = fx.hub_events();
    assert!(
        ingress_rows(&hub_events)
            .iter()
            .all(|row| row["route"] != "devices.channel" && row["route"] != "devices/channel"),
        "no console channel request was routed: {hub_events:?}"
    );
    assert!(
        hub_events
            .iter()
            .all(|row| !row["route"].as_str().unwrap_or("").contains("channel")),
        "no fixture event names a console channel: {hub_events:?}"
    );
    let role_text =
        fs::read_to_string(fx.hub_data().join("role.json")).expect("the hub role file exists");
    let role: Value = serde_json::from_str(&role_text).expect("role.json is JSON");
    assert!(
        role.get("console").is_none()
            && role.get("console_url").is_none()
            && role.get("console_token_file").is_none(),
        "the hub role names no console link: {role}"
    );
    assert!(
        !fx.hub_data().join("console.json").exists()
            && !fx.hub_data().join("console-token.json").exists(),
        "the hub data has no console link files"
    );

    // 3. No `sessions.json` anywhere in the fixture data; the old console session store is gone.
    let mut files = Vec::new();
    collect_files(fx.root(), &mut files);
    assert!(
        files
            .iter()
            .all(|path| path.file_name().and_then(|name| name.to_str()) != Some("sessions.json")),
        "no sessions.json anywhere under the fixture: {files:?}"
    );
    assert!(!fx.hub_data().join("sessions.json").exists());
    assert!(!fx.node_data().join("sessions.json").exists());

    // 4. S5 P4's pin-source conversion: node B boots its workspace pin from the console-free
    //    enrollment credential (`console-token.json`) alone. The dead loopback `console.json`
    //    link the pre-P4 fixture seeded is gone, and the node must carry no deployment link at
    //    all in this fixture (it was never enrolled against a hub origin here).
    assert!(
        fx.node_data().join("console-token.json").exists(),
        "node B's console-free pin credential exists"
    );
    assert!(
        !fx.node_data().join("console.json").exists(),
        "node B carries no dead console link: S5 P4 removed the console URL seed"
    );
}

// ---------------------------------------------------------------------------------------------
// 9. No cookie / wrong / expired / tampered assertion: 401 family with zero rows
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn no_cookie_journal_reads_are_401_and_write_no_rows() {
    let fx = Fixture::start().await;
    let signed = fx.sign_in_with_login_code().await;

    // Build the refused cookie family: no cookie, malformed, tampered signature, expired and
    // foreign-workspace assertions (the last two re-signed under the fixture's epoch-1 subkey, so
    // the refusal is the verifier's claim check and not merely a broken signature). The expired
    // claim is ten minutes past its expiry: the entry deliberately allows CLOCK_SKEW_MS (five
    // minutes) of skew, so "expired" means beyond that window.
    let now = now_ms();
    let expired = resigned_assertion_cookie(&signed, |assertion| {
        assertion.expires_at_ms = now.saturating_sub(600_000);
        assertion.issued_at_ms = now.saturating_sub(660_000);
    });
    let foreign = resigned_assertion_cookie(&signed, |assertion| {
        assertion.workspace = "aa".repeat(16);
    });
    let tampered = tampered_assertion_cookie(&signed);
    let cases: Vec<(&str, Option<String>)> = vec![
        ("no cookie", None),
        (
            "malformed assertion cookie",
            Some("summrise_entry=not-a-cookie".to_owned()),
        ),
        (
            "refresh cookie only (no assertion)",
            Some(format!(
                "summrise_entry_refresh={}",
                signed.refresh_cookie()
            )),
        ),
        (
            "tampered assertion signature",
            Some(format!("summrise_entry={tampered}")),
        ),
        (
            "expired assertion",
            Some(format!("summrise_entry={expired}")),
        ),
        (
            "foreign-workspace assertion",
            Some(format!("summrise_entry={foreign}")),
        ),
    ];

    let before_ingress = ingress_rows(&fx.hub_events()).len();
    let before_hub_begins = begins(&fx.hub_events()).len();
    let before_hub_ends = ends(&fx.hub_events()).len();
    let before_node_begins = begins(&fx.node_events()).len();
    let before_node_ends = ends(&fx.node_events()).len();
    let node_events_before = fx.node_events();
    let audit_before = audit_rows(&fx, signed.cookie.as_str()).await;

    // Every J row refuses the whole family as 401 `entry_auth_required`; `/audit*` has no rows to
    // write, and the target reads must not dial before the auth gate.
    let routes = [
        format!("/journal/read?device={}", fx.node_id),
        format!("/journal/day?device={}&from=0&to=1", fx.node_id),
        format!("/audit/join?device={}&traces=a", fx.node_id),
        "/audit".to_owned(),
        "/audit?limit=10".to_owned(),
        "/audit/export?from=0&to=1".to_owned(),
        "/audit/source".to_owned(),
        "/audit/day".to_owned(),
    ];
    for (label, cookie) in &cases {
        for path in &routes {
            let answer = get_entry(&fx, cookie.as_deref(), path).await;
            assert_eq!(answer.status(), 401, "{label} on {path}: {}", answer.text());
            let body = answer.json();
            assert_eq!(
                body["error"], "entry_auth_required",
                "{label} on {path}: {body}"
            );
            assert_eq!(body["status"], 401, "{label} on {path}: {body}");
        }
    }

    // The auth gate runs before every read handler: zero ingress, zero target pair, zero audit row.
    // No call was made in this test, so the audit index is empty; node B was never dialed.
    let audit_with_cookie = get_entry(&fx, Some(signed.cookie.as_str()), "/audit?limit=1000").await;
    assert_eq!(
        audit_with_cookie.status(),
        200,
        "the audit index answers the real cookie: {}",
        audit_with_cookie.text()
    );
    let audit_after = audit_with_cookie.json();
    assert_eq!(
        audit_after,
        Value::Array(audit_before.clone()),
        "no refused read wrote an audit row: {}",
        audit_with_cookie.text()
    );
    let audit_rows_after = get_entry(&fx, None, "/audit").await;
    assert_eq!(
        audit_rows_after.status(),
        401,
        "the audit index itself needs the cookie: {}",
        audit_rows_after.text()
    );
    settle().await;
    assert_eq!(
        ingress_rows(&fx.hub_events()).len(),
        before_ingress,
        "refused reads write no ingress row"
    );
    assert_eq!(
        begins(&fx.hub_events()).len(),
        before_hub_begins,
        "refused reads write no hub target pair"
    );
    assert_eq!(
        ends(&fx.hub_events()).len(),
        before_hub_ends,
        "refused reads write no hub target end"
    );
    assert_eq!(
        begins(&fx.node_events()).len(),
        before_node_begins,
        "refused reads never dial node B"
    );
    assert_eq!(ends(&fx.node_events()).len(), before_node_ends);
    assert_eq!(
        fx.node_events(),
        node_events_before,
        "node B's event log is untouched"
    );
    assert!(
        !fx.hub_data().join("sessions.json").exists(),
        "no console sessions.json is written"
    );

    // Finally, the same routes answer for the real cookie: the refusals above were the cookie,
    // not a broken route table. (The target reads here do dial node B; the zero-row proof above
    // is complete before this positive pass.)
    for path in &routes {
        let answer = get_entry(&fx, Some(signed.cookie.as_str()), path).await;
        assert_eq!(
            answer.status(),
            200,
            "the real login cookie answers {path}: {}",
            answer.text()
        );
    }
}
