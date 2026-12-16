#![cfg(unix)]
//! O23 joint hub-origin proof: the real hub entry, the real control store and a real target node.
//! Includes the O18 page-door credential bridge proof: a real page-shape credential (`page:<32
//! hex>` target, `PageApi` binding over the wrapper, subkey-signed assertion) reaches remote and
//! self targets through `/mcp`, with closed zero-row refusals and authority preserved.
//!
//! Two `summrise-device` processes (a hub and node B) joined through the in-process mesh broker,
//! driven over plain loopback HTTP against the hub entry. No console process or console channel
//! exists in this fixture; the hub entry's MCP doors are served by the hub itself, and node B's
//! workspace pin boots from its seeded enrollment credential (a dead loopback URL).
//!
//! The fixture root pin is embedded at build time (`SUMMRISE_CONSOLE_GRANT_KEY`). See
//! `tests/common/mod.rs` for the exact build/run command, the root public key and the S4b reuse
//! seam; `Fixture::start` fails with that instruction when the binary's pin does not match.
//!
//! Every forward attempt is checked one-to-one:
//! - one `entry_route` row in `<hub data>/events.jsonl` (route, target peer, trace, status, bytes),
//! - exactly one target audit pair (`begin` with `call == trace` + matching `end`) in the target's
//!   `events.jsonl` (node B for remote calls, the hub itself for self calls),
//! - no row at all for pre-dial refusals.

mod common;

use std::collections::BTreeSet;

use serde_json::{json, Value};
use summrise_protocol::Role as ProtocolRole;

use common::*;

const ALL: &str = "/mcp/all";

fn device_door(id: &str) -> String {
    format!("/mcp/{id}")
}

/// The wrapper for `/mcp` with a JSON-RPC ping inside.
fn raw_ping(id: u64) -> Value {
    jsonrpc("ping", Some(id), Value::Null)
}

/// Wait until exactly one new ingress row exists and return it.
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

/// Wait until the target wrote exactly one begin for `trace`, then return its id.
async fn wait_target_begin(what: &str, events: impl Fn() -> Vec<Value>, trace: &str) -> u64 {
    wait_until(&format!("{what} begin for {trace}"), || {
        !begin_for_trace(&events(), trace).is_empty()
    })
    .await;
    let events = events();
    let begins = begin_for_trace(&events, trace);
    assert_eq!(
        begins.len(),
        1,
        "{what}: exactly one target begin for trace {trace}: {begins:?}"
    );
    begins[0]["id"]
        .as_u64()
        .unwrap_or_else(|| panic!("{what}: target begin id is a u64: {}", begins[0]))
}

/// Wait until the target wrote the matching end for `id`.
async fn wait_target_end(what: &str, events: impl Fn() -> Vec<Value>, id: u64, trace: &str) {
    wait_until(&format!("{what} end for {trace}"), || {
        !end_for_id(&events(), id).is_empty()
    })
    .await;
    let events = events();
    let ends = end_for_id(&events, id);
    assert_eq!(
        ends.len(),
        1,
        "{what}: exactly one target end for id {id} (trace {trace}): {ends:?}"
    );
}

/// Wait for one target audit pair on the node for `trace` and assert its peer is the hub.
async fn wait_node_pair(fx: &Fixture, trace: &str, expected_peer: Option<&str>) -> (Value, Value) {
    let id = wait_target_begin("node B", || fx.node_events(), trace).await;
    wait_target_end("node B", || fx.node_events(), id, trace).await;
    let events = fx.node_events();
    let (begin, end, _) = assert_target_pair(&events, trace, expected_peer);
    (begin.clone(), end.clone())
}

/// Wait for one target audit pair on the hub itself (self execution) for `trace`.
async fn wait_hub_pair(fx: &Fixture, trace: &str, expected_peer: Option<&str>) -> (Value, Value) {
    let id = wait_target_begin("hub self", || fx.hub_events(), trace).await;
    wait_target_end("hub self", || fx.hub_events(), id, trace).await;
    let events = fx.hub_events();
    let (begin, end, _) = assert_target_pair(&events, trace, expected_peer);
    (begin.clone(), end.clone())
}

/// Snapshot the counts that must not move on a pre-dial refusal.
#[derive(Debug, PartialEq, Eq)]
struct RowCounts {
    ingress: usize,
    hub_begins: usize,
    node_begins: usize,
}

fn row_counts(fx: &Fixture) -> RowCounts {
    RowCounts {
        ingress: ingress_rows(&fx.hub_events()).len(),
        hub_begins: begins(&fx.hub_events()).len(),
        node_begins: begins(&fx.node_events()).len(),
    }
}

async fn assert_no_new_rows(label: &str, fx: &Fixture, before: &RowCounts) {
    settle().await;
    assert_eq!(
        &row_counts(fx),
        before,
        "{label}: no ingress row and no target pair may be written"
    );
}

/// A fixture driving exactly one `/mcp/all` tools/call to node B, returning the trace.
async fn aggregate_call_to_node(fx: &Fixture, id: u64) -> (HttpResponse, String) {
    let before = ingress_rows(&fx.hub_events()).len();
    let before_pairs = begins(&fx.node_events()).len();
    let body = tools_call(id, "state.get", json!({"device": fx.node_id}));
    let response = fx
        .mcp(ALL, Some(&fx.fleet_token), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    assert_state_ok(&response);
    let ingress = next_ingress(fx, before).await;
    let trace = ingress["trace"]
        .as_str()
        .unwrap_or_else(|| panic!("ingress trace is a string: {ingress}"))
        .to_owned();
    let (begin, end) = wait_node_pair(fx, &trace, Some(&fx.hub_id)).await;
    assert_eq!(
        begins(&fx.node_events()).len(),
        before_pairs + 1,
        "one target pair only"
    );
    assert_eq!(begin["tool"], "state.get");
    assert!(end["ok"] == true);
    (response, trace)
}

// ---------------------------------------------------------------------------------------------
// 1. Local answers: the hub's own initialize/ping/unknown-method, no target, no ingress.
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn initialize_ping_and_unknown_method_are_local_with_no_rows() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);

    // `/mcp/all` initialize is answered by the entry itself under its own name.
    let response = fx
        .mcp(
            ALL,
            Some(&fx.fleet_token),
            &[],
            jsonrpc("initialize", Some(41), json!({})).to_string(),
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    let body = response.json();
    assert_eq!(body["id"], 41);
    assert_eq!(body["result"]["serverInfo"]["name"], "summrise-entry");
    assert!(body["result"].get("instructions").is_some());

    // Ping, a JSON-RPC notification (202 empty) and an unknown method stay local.
    let response = fx
        .mcp(
            ALL,
            Some(&fx.fleet_token),
            &[],
            jsonrpc("ping", Some(42), Value::Null).to_string(),
        )
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.json(),
        json!({"jsonrpc":"2.0","id":42,"result":{}})
    );

    let response = fx
        .mcp(
            ALL,
            Some(&fx.fleet_token),
            &[],
            jsonrpc("ping", None, Value::Null).to_string(),
        )
        .await;
    assert_eq!(response.status(), 202);
    assert!(response.body.is_empty(), "a notification answers empty 202");

    let response = fx
        .mcp(
            ALL,
            Some(&fx.fleet_token),
            &[],
            jsonrpc("resources/list", Some(43), json!({})).to_string(),
        )
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(response.json()["id"], 43);
    assert_eq!(response.json()["error"]["code"], -32601);

    // `/mcp/:device` initialize is local too, with the device's own door name and no target call.
    let response = fx
        .mcp(
            &device_door(&fx.node_id),
            Some(&fx.node_token),
            &[],
            jsonrpc("initialize", Some(44), json!({})).to_string(),
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    let body = response.json();
    assert_eq!(body["id"], 44);
    assert_eq!(body["result"]["serverInfo"]["name"], "summrise-entry");
    assert!(
        body["result"]["instructions"]
            .as_str()
            .is_some_and(|text| text.contains(&fx.node_id)),
        "device initialize names the reached device: {body}"
    );

    assert_no_new_rows("local answers", &fx, &before).await;
}

// ---------------------------------------------------------------------------------------------
// 2. Presence: the hub entry attaches self presence, so its own row is online and remote rows
// are offline. An aggregate token whose scope holds no online device (node B only) still gets
// the closed 503 + Retry-After and writes no row.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn fleet_tools_list_without_an_online_scoped_device_is_closed_503_with_retry_after() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);
    let body = jsonrpc("tools/list", Some(1), json!({}));
    let response = fx
        .mcp(ALL, Some(&fx.fleet_b_only), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 503, "{}", response.text());
    let json = response.json();
    assert_eq!(json["error"], "devices not connected");
    assert!(
        json["message"]
            .as_str()
            .is_some_and(|message| message.contains("connected")),
        "the closed refusal says no machine is connected: {json}"
    );
    let retry = response
        .header("retry-after")
        .expect("the closed aggregate tools/list carries Retry-After");
    assert!(
        retry.parse::<u64>().is_ok_and(|seconds| seconds >= 1),
        "Retry-After is a positive integer: {retry:?}"
    );
    assert_no_new_rows("no online scoped device", &fx, &before).await;
}

/// Self presence is the one presence seam: an aggregate token whose scope includes the hub
/// selects the online hub self for `tools/list` (node B is offline), in-process, with the
/// scope's `device` argument and no target pair. Remote-only scopes keep the closed 503 above.
#[tokio::test]
async fn fleet_tools_list_selects_the_online_hub_self_when_it_is_in_scope() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);
    let body = jsonrpc("tools/list", Some(2), json!({}));
    let response = fx
        .mcp(ALL, Some(&fx.fleet_token), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    let json = response.json();
    let tools = json["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list returns tools: {json}"));
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool name"))
        .collect();
    assert!(
        names.contains(&"state.get") && names.contains(&"files.read"),
        "the token's tools are listed: {names:?}"
    );
    // The two-device aggregate scope names both machines in the injected device argument.
    let device = tools
        .iter()
        .find(|tool| tool["name"] == "state.get")
        .and_then(|tool| tool["inputSchema"]["properties"]["device"]["description"].as_str())
        .unwrap_or_else(|| panic!("state.get carries the device argument: {tools:?}"));
    assert!(device.contains(&fx.node_id), "node-b is in scope: {device}");
    assert!(device.contains(&fx.hub_id), "the hub is in scope: {device}");

    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    let hub_events = fx.hub_events();
    let row = single_ingress(&hub_events, &trace, "mcp.aggregate", &fx.hub_id, 200);
    assert_eq!(
        row["bytes"].as_u64(),
        Some(response.body.len() as u64),
        "the ingress bytes equal the response body length"
    );
    settle().await;
    assert!(
        begin_for_trace(&fx.node_events(), &trace).is_empty(),
        "a self tools/list never reaches node B"
    );
    assert!(
        begin_for_trace(&hub_events, &trace).is_empty(),
        "tools/list writes no target audit pair"
    );
    assert_eq!(row_counts(&fx).node_begins, before.node_begins);
    assert_eq!(row_counts(&fx).hub_begins, before.hub_begins);
}

// ---------------------------------------------------------------------------------------------
// 3. Token `/mcp/all` tools/call: one ingress row, exactly one target pair, trace/bytes/status.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn fleet_tools_call_reaches_node_b_with_one_ingress_and_one_pair() {
    let fx = Fixture::start().await;
    let before_hub_begins = begins(&fx.hub_events()).len();
    let (response, trace) = aggregate_call_to_node(&fx, 1).await;
    assert_state_ok(&response);

    let hub_events = fx.hub_events();
    let ingress = single_ingress(&hub_events, &trace, "mcp.aggregate", &fx.node_id, 200);
    assert_eq!(
        ingress["bytes"].as_u64(),
        Some(response.body.len() as u64),
        "the ingress row's bytes equal the response body length"
    );
    assert_eq!(
        begins(&hub_events).len(),
        before_hub_begins,
        "a remote target call writes no hub target pair"
    );
    assert!(
        begin_for_trace(&hub_events, &trace).is_empty(),
        "the hub is the ingress, not the target"
    );
    assert_eq!(
        ingress_rows(&hub_events).len(),
        1,
        "exactly one ingress row for the one forward"
    );

    let node_events = fx.node_events();
    let (begin, end, _) = assert_target_pair(&node_events, &trace, Some(&fx.hub_id));
    assert_eq!(begin["tool"], "state.get");
    assert_eq!(end["ok"], true);
    assert_eq!(
        begins(&node_events).len(),
        1,
        "exactly one target audit pair on node B"
    );
    assert_eq!(
        node_events
            .iter()
            .filter(|row| row["event"] == "end")
            .count(),
        1,
        "no stray target end row"
    );
}

// ---------------------------------------------------------------------------------------------
// 4. Device token `/mcp/:device` tools/list: filtered, no injected device arg, no aliases, no pair.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn device_tools_list_is_filtered_without_device_argument_or_aliases() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);
    let door = device_door(&fx.node_id);
    let body = jsonrpc("tools/list", Some(7), json!({}));
    let response = fx
        .mcp(&door, Some(&fx.node_token), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    let json = response.json();
    let tools = json["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list returns tools: {json}"));
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool name"))
        .collect();
    // A tool list is always admitted for the three transaction control-plane verbs; the
    // token's own two tools are the rest of the filtered list.
    let mut expected: BTreeSet<&str> = TOOLS.iter().copied().collect();
    expected.extend(["txn.begin", "txn.commit", "txn.abort"]);
    let got: BTreeSet<&str> = names.iter().copied().collect();
    assert_eq!(
        got, expected,
        "the token's tools plus the control-plane verbs are the whole list: {names:?}"
    );
    assert_eq!(names.len(), 5, "no duplicate or alias row: {names:?}");
    for tool in tools {
        assert!(
            tool["inputSchema"]
                .get("properties")
                .and_then(|p| p.get("device"))
                .is_none(),
            "no injected device argument on /mcp/:device: {tool}"
        );
        let name = tool["name"].as_str().expect("a name");
        assert!(
            TOOLS.contains(&name) || matches!(name, "txn.begin" | "txn.commit" | "txn.abort"),
            "no renamed alias is advertised: {name}"
        );
    }

    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    let hub_events = fx.hub_events();
    let row = single_ingress(&hub_events, &trace, "mcp.device", &fx.node_id, 200);
    assert_eq!(
        row["bytes"].as_u64(),
        Some(response.body.len() as u64),
        "filtered tools/list bytes are the relayed body's length"
    );
    settle().await;
    assert!(
        begin_for_trace(&fx.node_events(), &trace).is_empty(),
        "tools/list writes no target audit pair"
    );
    assert_eq!(row_counts(&fx).node_begins, before.node_begins);
    assert_eq!(row_counts(&fx).hub_begins, before.hub_begins);
}

// ---------------------------------------------------------------------------------------------
// 5. Device token `/mcp/:device` tools/call: one ingress, one target pair, result text.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn device_tools_call_forwards_and_writes_one_pair() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);
    let door = device_door(&fx.node_id);
    let body = tools_call(1, "state.get", json!({}));
    let response = fx
        .mcp(&door, Some(&fx.node_token), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    assert_state_ok(&response);
    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    let (begin, end) = wait_node_pair(&fx, &trace, Some(&fx.hub_id)).await;
    assert_eq!(begin["tool"], "state.get");
    assert_eq!(end["ok"], true);

    let hub_events = fx.hub_events();
    let row = single_ingress(&hub_events, &trace, "mcp.device", &fx.node_id, 200);
    assert_eq!(row["bytes"].as_u64(), Some(response.body.len() as u64));
    assert_eq!(begins(&hub_events).len(), before.hub_begins);
    assert_eq!(begins(&fx.node_events()).len(), before.node_begins + 1);
}

// ---------------------------------------------------------------------------------------------
// 6. Principal `/mcp`: one mcp.proxy ingress, one target pair, console caller, poll ignored.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn principal_proxy_tools_call_reaches_node_and_poll_is_ignored() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);

    // Plain wrapper.
    let wrapper = proxy_wrapper(&fx.node_id, tools_call(1, "state.get", json!({})));
    let header = fx.principal_header(&fx.node_id, &wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    assert_state_ok(&response);
    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    let (begin, end) = wait_node_pair(&fx, &trace, None).await;
    assert_eq!(begin["tool"], "state.get");
    assert_eq!(end["ok"], true);
    let hub_events = fx.hub_events();
    let row = single_ingress(&hub_events, &trace, "mcp.proxy", &fx.node_id, 200);
    assert_eq!(row["bytes"].as_u64(), Some(response.body.len() as u64));
    assert!(
        begin.get("token_id").is_none(),
        "a principal call carries no API token id: {begin}"
    );
    assert_eq!(begins(&hub_events).len(), before.hub_begins);

    // `poll: true` is accepted and ignored: still one ingress row and one target pair.
    let before_poll = row_counts(&fx);
    let mut wrapper = proxy_wrapper(&fx.node_id, tools_call(2, "state.get", json!({})));
    wrapper["poll"] = json!(true);
    let header = fx.principal_header(&fx.node_id, &wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(
        response.status(),
        200,
        "poll:true is accepted: {}",
        response.text()
    );
    assert_state_ok(&response);
    let ingress = next_ingress(&fx, before_poll.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    wait_node_pair(&fx, &trace, None).await;
    let hub_events = fx.hub_events();
    single_ingress(&hub_events, &trace, "mcp.proxy", &fx.node_id, 200);
    assert_eq!(begins(&fx.node_events()).len(), before_poll.node_begins + 1);
    assert_eq!(begins(&hub_events).len(), before_poll.hub_begins);
}

// ---------------------------------------------------------------------------------------------
// 7. Grant bearer on `/mcp/:device`: presented grant reaches the target, no token id anywhere.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn grant_bearer_reaches_target_without_token_id() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);
    let door = device_door(&fx.node_id);
    let body = tools_call(1, "state.get", json!({}));
    let response = fx
        .mcp(&door, Some(&fx.grant_bearer), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    assert_state_ok(&response);
    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    let (begin, end) = wait_node_pair(&fx, &trace, Some(&fx.hub_id)).await;
    assert_eq!(begin["tool"], "state.get");
    assert_eq!(end["ok"], true);
    assert!(
        begin.get("token_id").is_none(),
        "a presented grant has no token record: {begin}"
    );
    assert!(
        end.get("token_id").is_none(),
        "the target end names no token id: {end}"
    );
    let hub_events = fx.hub_events();
    let row = single_ingress(&hub_events, &trace, "mcp.device", &fx.node_id, 200);
    assert_eq!(row["bytes"].as_u64(), Some(response.body.len() as u64));
    assert!(
        row.get("token_id").is_none(),
        "the entry_route row has no token id: {row}"
    );
    assert_eq!(row_counts(&fx).hub_begins, before.hub_begins);
    assert_eq!(row_counts(&fx).node_begins, before.node_begins + 1);
}

// ---------------------------------------------------------------------------------------------
// 8. Self targets on all three doors: one ingress + one hub pair each, no dial to node B.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn self_targets_on_all_three_doors_run_on_the_hub_without_dialing() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);

    // (a) `/mcp/all` with an explicit device id naming the hub.
    let body = tools_call(1, "state.get", json!({"device": fx.hub_id}));
    let response = fx
        .mcp(ALL, Some(&fx.fleet_token), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    assert_state_ok(&response);
    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    let (_begin, end) = wait_hub_pair(&fx, &trace, Some(&fx.hub_id)).await;
    assert_eq!(end["ok"], true);
    single_ingress(&fx.hub_events(), &trace, "mcp.aggregate", &fx.hub_id, 200);
    assert_eq!(
        begins(&fx.node_events()).len(),
        before.node_begins,
        "a self call never reaches node B"
    );

    // (b) `/mcp/:device` with a device token scoped to the hub.
    let before = row_counts(&fx);
    let door = device_door(&fx.hub_id);
    let body = tools_call(2, "state.get", json!({}));
    let response = fx
        .mcp(&door, Some(&fx.hub_token), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    assert_state_ok(&response);
    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    wait_hub_pair(&fx, &trace, Some(&fx.hub_id)).await;
    single_ingress(&fx.hub_events(), &trace, "mcp.device", &fx.hub_id, 200);
    assert_eq!(begins(&fx.node_events()).len(), before.node_begins);

    // (c) `/mcp` principal naming the hub.
    let before = row_counts(&fx);
    let wrapper = proxy_wrapper(&fx.hub_id, tools_call(3, "state.get", json!({})));
    let header = fx.principal_header(&fx.hub_id, &wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    assert_state_ok(&response);
    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    wait_hub_pair(&fx, &trace, None).await;
    single_ingress(&fx.hub_events(), &trace, "mcp.proxy", &fx.hub_id, 200);
    assert_eq!(begins(&fx.node_events()).len(), before.node_begins);
}

// ---------------------------------------------------------------------------------------------
// 9. Token refusals: 401 family, zero ingress, zero target pairs.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn token_refusals_are_401_with_zero_ingress_and_zero_pairs() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);
    let node_door = device_door(&fx.node_id);
    let list_body = jsonrpc("tools/list", Some(1), json!({})).to_string();
    let cases: Vec<(&str, &str, &str)> = vec![
        ("unknown token", &node_door, &fx.unknown_token),
        ("expired token", &node_door, &fx.expired_token),
        ("stale token", &node_door, &fx.stale_token),
        ("member token", &node_door, &fx.member_token),
        ("fleet token on a device door", &node_door, &fx.fleet_token),
        ("device token on the aggregate door", ALL, &fx.node_token),
        ("another device's token", &node_door, &fx.hub_token),
    ];
    for (label, path, token) in cases {
        let response = fx.mcp(path, Some(token), &[], list_body.clone()).await;
        assert_eq!(response.status(), 401, "{label}: {}", response.text());
        assert_eq!(
            response.json()["error"],
            "unauthorized",
            "{label}: {}",
            response.text()
        );
        assert_no_new_rows(label, &fx, &before).await;
    }
}

// ---------------------------------------------------------------------------------------------
// 10. Unknown device 404, out-of-scope bytes equal unknown bytes, zero rows.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn unknown_device_is_404_and_out_of_scope_bytes_equal_unknown_bytes() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);

    // The ghost token is valid, its device row was removed: 404 unknown_device.
    let ghost_door = device_door(&fx.ghost_id);
    let body = jsonrpc("tools/list", Some(1), json!({}));
    let response = fx
        .mcp(&ghost_door, Some(&fx.ghost_token), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 404, "{}", response.text());
    assert_eq!(response.json()["error"], "unknown_device");
    assert_no_new_rows("ghost device", &fx, &before).await;

    // The fleet B-only token calling the hub (registered, out of scope) and a nonexistent id
    // (unknown) answer the same closed 404 shape and refusal template: the only difference is
    // the requested id the caller itself sent, echoed in `data.device` and the sentence. The
    // anti-oracle invariant is that no other fact differs; normalize the echoed id and compare.
    let out_of_scope = tools_call(2, "state.get", json!({"device": fx.hub_id}));
    let response_out = fx
        .mcp(ALL, Some(&fx.fleet_b_only), &[], out_of_scope.to_string())
        .await;
    let nonexistent = "ff".repeat(32);
    let unknown = tools_call(2, "state.get", json!({"device": nonexistent}));
    let response_unknown = fx
        .mcp(ALL, Some(&fx.fleet_b_only), &[], unknown.to_string())
        .await;
    assert_eq!(response_out.status(), 404, "{}", response_out.text());
    assert_eq!(
        response_unknown.status(),
        404,
        "{}",
        response_unknown.text()
    );
    let out_json = response_out.json();
    let unknown_json = response_unknown.json();
    assert_eq!(out_json["error"]["code"], -32602);
    assert_eq!(unknown_json["error"]["code"], -32602);
    assert_eq!(out_json["error"]["data"]["device"], fx.hub_id);
    assert_eq!(unknown_json["error"]["data"]["device"], nonexistent);
    let normalize = |body: &[u8], id: &str| {
        String::from_utf8_lossy(body)
            .replace(id, "<requested>")
            .into_bytes()
    };
    assert_eq!(
        normalize(&response_out.body, &fx.hub_id),
        normalize(&response_unknown.body, &nonexistent),
        "out-of-scope and unknown differ only in the echoed requested id"
    );
    assert_no_new_rows("out of scope / unknown", &fx, &before).await;
}

// ---------------------------------------------------------------------------------------------
// 11. Principal 403s on `/mcp`: another workspace is unknown, a bad proof is unauthorized.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn principal_workspace_mismatch_is_403_unknown_and_tamper_is_403_unauthorized() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);
    let wrapper = proxy_wrapper(&fx.node_id, tools_call(1, "state.get", json!({})));

    let foreign = fx.foreign_workspace_principal_header(&fx.node_id, &wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", foreign.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 403, "{}", response.text());
    assert_eq!(response.json()["error"], "unknown");
    assert_no_new_rows("foreign workspace principal", &fx, &before).await;

    let tampered = fx.tampered_principal_header(&fx.node_id, &wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", tampered.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 403, "{}", response.text());
    assert_eq!(response.json()["error"], "unauthorized");
    assert_no_new_rows("tampered principal", &fx, &before).await;
}

// ---------------------------------------------------------------------------------------------
// 11b. O18 page-door credential on `/mcp`: real page target + PageApi binding, then bridge.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn page_credential_call_tool_reaches_remote_and_self_through_the_bridge() {
    let fx = Fixture::start().await;

    // Remote target: the page's real random `page:<32 hex>` target with a `PageApi` binding over
    // the exact wrapper. The entry verifies it at the page door and bridges to a target-bound
    // portable child; the target admits that child and runs the tool.
    let before = row_counts(&fx);
    let wrapper = proxy_wrapper(&fx.node_id, tools_call(1, "state.get", json!({})));
    let header = fx.page_header(&wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    assert_state_ok(&response);
    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    let (begin, end) = wait_node_pair(&fx, &trace, None).await;
    assert_eq!(begin["tool"], "state.get");
    assert_eq!(end["ok"], true);
    assert!(
        begin.get("token_id").is_none(),
        "a bridged page credential carries no token id: {begin}"
    );
    let hub_events = fx.hub_events();
    let row = single_ingress(&hub_events, &trace, "mcp.proxy", &fx.node_id, 200);
    assert_eq!(row["bytes"].as_u64(), Some(response.body.len() as u64));
    assert_eq!(begins(&fx.node_events()).len(), before.node_begins + 1);
    assert_eq!(begins(&hub_events).len(), before.hub_begins);

    // Self target: the same page credential with the entry's own `page:<hub peer prefix>` target.
    let before = row_counts(&fx);
    let wrapper = proxy_wrapper(&fx.hub_id, tools_call(2, "state.get", json!({})));
    let header = fx.page_header_entry_page(&wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    assert_state_ok(&response);
    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    let (begin, end) = wait_hub_pair(&fx, &trace, None).await;
    assert_eq!(begin["tool"], "state.get");
    assert_eq!(end["ok"], true);
    single_ingress(&fx.hub_events(), &trace, "mcp.proxy", &fx.hub_id, 200);
    assert_eq!(begins(&fx.node_events()).len(), before.node_begins);

    // An owner/admin page assertion also passes, on the remote door.
    let before = row_counts(&fx);
    let wrapper = proxy_wrapper(&fx.node_id, tools_call(3, "state.get", json!({})));
    let header = fx.page_header_for_role(&wrapper, ProtocolRole::Admin);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    assert_state_ok(&response);
    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    wait_node_pair(&fx, &trace, None).await;
    single_ingress(&fx.hub_events(), &trace, "mcp.proxy", &fx.node_id, 200);
}

#[tokio::test]
async fn page_credential_refusals_are_closed_403_with_zero_rows() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);
    let wrapper = proxy_wrapper(&fx.node_id, tools_call(1, "state.get", json!({})));

    // The wrapper changed after the proof was made: the PageApi binding no longer matches.
    let header = fx.page_header(&wrapper);
    let mut changed = wrapper.clone();
    changed["request"]["params"]["arguments"]["tampered"] = json!(true);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            changed.to_string(),
        )
        .await;
    assert_eq!(response.status(), 403, "{}", response.text());
    assert_eq!(response.json()["error"], "unauthorized");
    assert_no_new_rows("page tampered wrapper", &fx, &before).await;

    // A different valid page target cannot be substituted without the holder's signature; a
    // malformed page target is refused at the wire shape. Both are closed with no rows.
    let header = fx.page_header(&wrapper);
    let mut redirected: Value = serde_json::from_str(&header).expect("the page header is JSON");
    redirected["proof"]["proof"]["target"] = json!(format!("page:{:032x}", 0xdead_beef_u64));
    let redirected = redirected.to_string();
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", redirected.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 403, "{}", response.text());
    assert_eq!(response.json()["error"], "unauthorized");
    assert_no_new_rows("page wrong page id", &fx, &before).await;

    let mut malformed: Value = serde_json::from_str(&header).expect("the page header is JSON");
    malformed["proof"]["proof"]["target"] = json!("page:not-hex");
    let malformed = malformed.to_string();
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", malformed.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 400, "{}", response.text());
    assert_eq!(response.json()["error"], "malformed");
    assert_no_new_rows("page malformed target", &fx, &before).await;

    // Tampered holder proof and tampered assertion signatures.
    for (label, header) in [
        ("page tampered proof", fx.tampered_page_header(&wrapper)),
        (
            "page tampered assertion",
            fx.tampered_assertion_page_header(&wrapper),
        ),
    ] {
        let response = fx
            .mcp(
                "/mcp",
                None,
                &[("x-summrise-principal-credential", header.as_str())],
                wrapper.to_string(),
            )
            .await;
        assert_eq!(response.status(), 403, "{label}: {}", response.text());
        assert_eq!(response.json()["error"], "unauthorized", "{label}");
        assert_no_new_rows(label, &fx, &before).await;
    }

    // The assertion audience names another door than the page target its proof names.
    let header = fx.wrong_target_page_header(&wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 403, "{}", response.text());
    assert_eq!(response.json()["error"], "unauthorized");
    assert_no_new_rows("page wrong target", &fx, &before).await;

    // Expired page assertion.
    let header = fx.expired_page_header(&wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 403, "{}", response.text());
    assert_eq!(response.json()["error"], "unauthorized");
    assert_no_new_rows("page expired assertion", &fx, &before).await;

    // The page door admits members; the MCP services door does not. Refused at the entry before
    // minting a child the target would refuse after a row.
    let header = fx.page_header_for_role(&wrapper, ProtocolRole::Member);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 403, "{}", response.text());
    assert_eq!(response.json()["error"], "unauthorized");
    assert_no_new_rows("page member role", &fx, &before).await;

    // Unknown target named by the wrapper: the target is resolved before the page proof, so the
    // closed answer is `unknown`, still with zero rows.
    let unknown_wrapper = proxy_wrapper(&"ff".repeat(32), tools_call(2, "state.get", json!({})));
    let header = fx.page_header(&unknown_wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            unknown_wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 403, "{}", response.text());
    assert_eq!(response.json()["error"], "unknown");
    assert_no_new_rows("page unknown target", &fx, &before).await;
}

#[tokio::test]
async fn page_credential_replay_is_refused_before_a_second_row() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);
    let wrapper = proxy_wrapper(&fx.node_id, tools_call(1, "state.get", json!({})));
    let header = fx.page_header(&wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    wait_node_pair(&fx, &trace, None).await;

    let after_first = row_counts(&fx);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 403, "{}", response.text());
    assert_eq!(response.json()["error"], "unauthorized");
    assert_no_new_rows("page credential replay", &fx, &after_first).await;
}

#[tokio::test]
async fn page_credential_preserves_destructive_consent_without_escalation() {
    let fx = Fixture::start().await;
    let workspace = fx.node_data().join("workspace");

    // The signed page assertion did not consent to destructive tools: the bridged child must not
    // invent consent. The target refuses the write with the principal approval refusal, and no
    // file appears.
    let wrapper = proxy_wrapper(
        &fx.node_id,
        tools_call(
            1,
            "files.write",
            json!({"path": "bridge-no-consent.txt", "content": "must not land"}),
        ),
    );
    let header = fx.page_header_with_authority(&wrapper, None, false);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    let body = response.json();
    let error = body
        .get("error")
        .unwrap_or_else(|| panic!("a destructive call without consent is refused: {body}"));
    assert_eq!(error["code"], -32002, "{body}");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("did not consent to destructive tools")),
        "the principal approval refusal names the missing consent: {body}"
    );
    assert!(
        !workspace.join("bridge-no-consent.txt").exists(),
        "no file may be written without destructive consent"
    );

    // A page assertion that did consent carries that consent through the child unchanged.
    let wrapper = proxy_wrapper(
        &fx.node_id,
        tools_call(
            2,
            "files.write",
            json!({"path": "bridge-consent.txt", "content": "consented"}),
        ),
    );
    let header = fx.page_header_with_authority(&wrapper, None, true);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    let body = response.json();
    assert_eq!(body.get("error"), None, "{}", response.text());
    // The call reaches the tool's own transaction gate (`session_required`) rather than the
    // principal approval refusal: the signed consent was carried into the child.
    assert!(
        result_text(&body).is_some_and(|text| text.contains("session_required")),
        "a consented destructive call passes the approval gate: {body}"
    );
    assert!(
        !workspace.join("bridge-consent.txt").exists(),
        "without a transaction session the tool still writes nothing"
    );
}

/// F1: the page's own session assertion carries destructive consent. A real operator signs in at
/// the entry (`POST /auth`), the page mints its assertion at `POST /principal/assertion`, and the
/// bridged `/mcp` destructive call clears the target's principal approval gate. The entry's
/// `/auth` cookie assertion keeps its own `allow_destructive: false`; the page mint is the page
/// tools' consent boundary.
#[tokio::test]
async fn an_operator_page_session_mint_carries_destructive_consent_through_the_bridge() {
    let fx = Fixture::start().await;
    let workspace = fx.node_data().join("workspace");

    // The operator signs in with the typed operator token at the entry's real `/auth` route.
    let session = fx.sign_in_operator().await;
    let entry_assertion = decode_entry_assertion(&session);
    assert_eq!(entry_assertion.assertion.role, ProtocolRole::Admin);
    assert_eq!(entry_assertion.assertion.principal, "00".repeat(16));
    assert!(
        !entry_assertion.assertion.allow_destructive,
        "the entry `/auth` cookie assertion keeps its own allowance (false)"
    );

    // The page then asks the control role for its own page assertion, bound to the page's holder
    // key and the exact `/mcp` wrapper it will send.
    let wrapper = proxy_wrapper(
        &fx.node_id,
        tools_call(
            1,
            "files.write",
            json!({"path": "bridge-operator-session.txt", "content": "consented"}),
        ),
    );
    let mint = fx.page_mint(&session, &wrapper).await;
    assert_eq!(mint.assertion.assertion.role, ProtocolRole::Admin);
    assert_eq!(mint.assertion.assertion.principal, "00".repeat(16));
    assert!(
        mint.assertion.assertion.allow_destructive,
        "an operator/admin browser session mints a destructive-consenting page assertion"
    );
    assert_eq!(
        mint.subkey.epoch, 1,
        "the minted assertion rides the epoch-1 subkey"
    );
    let minted_row = ingress_rows(&fx.hub_events())
        .into_iter()
        .rev()
        .find(|row| row["route"] == "assertion.mint")
        .unwrap_or_else(|| panic!("the page mint wrote one ingress row"));
    assert_eq!(minted_row["status"], 200, "{minted_row}");

    // The page credential goes through the entry's `/mcp` bridge: its destructive consent is
    // preserved into the child, so the target's principal approval gate no longer refuses it and
    // the call reaches the file tool's own transaction gate (`session_required`).
    let before = row_counts(&fx);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", mint.header.as_str())],
            wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 200, "{}", response.text());
    let body = response.json();
    assert_eq!(body.get("error"), None, "{}", response.text());
    assert!(
        result_text(&body).is_some_and(|text| text.contains("session_required")),
        "a consented page call clears the target approval gate: {body}"
    );
    assert!(
        !workspace.join("bridge-operator-session.txt").exists(),
        "without a transaction session the tool still writes nothing"
    );
    let ingress = next_ingress(&fx, before.ingress).await;
    let trace = ingress["trace"].as_str().expect("trace").to_owned();
    single_ingress(&fx.hub_events(), &trace, "mcp.proxy", &fx.node_id, 200);
    let id = wait_target_begin("node B", || fx.node_events(), &trace).await;
    wait_target_end("node B", || fx.node_events(), id, &trace).await;
    let events = fx.node_events();
    let begin_rows = begin_for_trace(&events, &trace);
    assert_eq!(begin_rows.len(), 1, "{begin_rows:?}");
    assert_eq!(begin_rows[0]["tool"], "files.write");
    assert_eq!(begin_rows[0]["decision"], "deny");
    let end_rows = end_for_id(&events, id);
    assert_eq!(end_rows.len(), 1, "{end_rows:?}");
    assert_eq!(end_rows[0]["ok"], false, "{}", end_rows[0]);
    assert_eq!(
        end_rows[0]["error_kind"], "session_required",
        "{}",
        end_rows[0]
    );
    assert_eq!(
        begins(&fx.hub_events()).len(),
        before.hub_begins,
        "the self target ran nothing: the call went to node B only"
    );
}

// ---------------------------------------------------------------------------------------------
// 12. Grant-bearer refusals: closed 403 codes, zero ingress/pairs.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn grant_bearer_refusals_are_403_with_zero_ingress_and_zero_pairs() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);
    let node_door = device_door(&fx.node_id);
    let body = jsonrpc("tools/list", Some(1), json!({})).to_string();

    // Corrupted signature: invalid_grant_signature.
    let response = fx
        .mcp(&node_door, Some(&fx.grant_bad_signature), &[], body.clone())
        .await;
    assert_eq!(response.status(), 403, "{}", response.text());
    assert_eq!(response.json(), json!({"error":"invalid_grant_signature"}));
    assert_no_new_rows("bad grant signature", &fx, &before).await;

    // A valid grant for node B presented on the hub device door: grant_device_mismatch.
    let hub_door = device_door(&fx.hub_id);
    let response = fx.mcp(&hub_door, Some(&fx.grant_bearer), &[], body).await;
    assert_eq!(response.status(), 403, "{}", response.text());
    assert_eq!(response.json(), json!({"error":"grant_device_mismatch"}));
    assert_no_new_rows("grant device mismatch", &fx, &before).await;
}

// ---------------------------------------------------------------------------------------------
// 13. Wire gates, body caps and pre-dial budget: closed codes with zero rows, never a dial.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn wire_gates_and_budgets_refuse_before_any_row_or_dial() {
    let fx = Fixture::start().await;
    let before = row_counts(&fx);
    let node_door = device_door(&fx.node_id);
    let raw = raw_ping(1).to_string();
    let authorization = format!("Bearer {}", fx.node_token);

    // No content type: 415 before auth.
    let response = fx
        .post_raw(
            &node_door,
            &[("authorization", authorization.as_str())],
            raw.clone(),
        )
        .await;
    assert_eq!(response.status(), 415, "{}", response.text());
    assert_eq!(response.json()["error"], "unsupported_media_type");
    assert_no_new_rows("415", &fx, &before).await;

    // Accept only SSE: 406.
    let response = fx
        .post_raw(
            &node_door,
            &[
                ("content-type", "application/json"),
                ("accept", "text/event-stream"),
                ("authorization", authorization.as_str()),
            ],
            raw.clone(),
        )
        .await;
    assert_eq!(response.status(), 406, "{}", response.text());
    assert_eq!(response.json()["error"], "not_acceptable");
    assert_no_new_rows("406", &fx, &before).await;

    // Malformed JSON: 400 -32700, no row.
    let response = fx
        .mcp(
            &node_door,
            Some(&fx.node_token),
            &[],
            "{not json".to_string(),
        )
        .await;
    assert_eq!(response.status(), 400, "{}", response.text());
    assert_eq!(response.json()["error"]["code"], -32700);
    assert_no_new_rows("parse error", &fx, &before).await;

    // `/mcp` with no principal: 401 with no WWW-Authenticate; a bearer alone is not an authority.
    let wrapper = proxy_wrapper(&fx.node_id, raw_ping(2));
    let response = fx.mcp("/mcp", None, &[], wrapper.to_string()).await;
    assert_eq!(response.status(), 401, "{}", response.text());
    assert_eq!(response.json()["error"], "unauthorized");
    assert_eq!(
        response.header("www-authenticate"),
        None,
        "a missing principal is not an HTTP bearer challenge"
    );
    assert_no_new_rows("/mcp no principal", &fx, &before).await;

    let response = fx
        .mcp("/mcp", Some(&fx.node_token), &[], wrapper.to_string())
        .await;
    assert_eq!(response.status(), 401, "{}", response.text());
    assert_eq!(response.json()["error"], "unauthorized");
    assert_eq!(response.header("www-authenticate"), None);
    assert_no_new_rows("/mcp bearer-only", &fx, &before).await;

    // `/mcp` wrapper carrying a grant: 400 unsupported_authority.
    let mut grant_wrapper = proxy_wrapper(&fx.node_id, raw_ping(3));
    grant_wrapper["grant"] = json!({"whatever": true});
    let header = fx.principal_header(&fx.node_id, &grant_wrapper);
    let response = fx
        .mcp(
            "/mcp",
            None,
            &[("x-summrise-principal-credential", header.as_str())],
            grant_wrapper.to_string(),
        )
        .await;
    assert_eq!(response.status(), 400, "{}", response.text());
    assert_eq!(response.json()["error"], "unsupported_authority");
    assert_no_new_rows("/mcp wrapper grant", &fx, &before).await;

    // Exact-frame budget (> 1 MiB): 413, no dial, no row.
    let huge = "x".repeat(1024 * 1024 + 1024);
    let body = tools_call(4, "state.get", json!({"pad": huge}));
    let response = fx
        .mcp(&node_door, Some(&fx.node_token), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 413, "{}", response.text());
    assert_eq!(response.json()["error"], "payload_too_large");
    assert_no_new_rows("frame budget", &fx, &before).await;

    // The 8 MiB body cap: 413, no dial, no row.
    let huge = "x".repeat(8 * 1024 * 1024 + 1024);
    let body = json!({"jsonrpc":"2.0","id":5,"method":"ping","pad": huge});
    let response = fx
        .mcp(&node_door, Some(&fx.node_token), &[], body.to_string())
        .await;
    assert_eq!(response.status(), 413, "{}", response.text());
    assert_eq!(response.json()["error"], "payload_too_large");
    assert_no_new_rows("body cap", &fx, &before).await;
}

// ---------------------------------------------------------------------------------------------
// 14. S4b audit row + reuse seam: the `mcp` row lands in `<hub data>/audit.db`, events.jsonl keeps
//     the ingress row + trace join.
// ---------------------------------------------------------------------------------------------

/// The hub audit index's rows (`<hub data>/audit.db`), newest first, parsed as JSON.
fn hub_audit_rows(fx: &Fixture) -> Vec<Value> {
    let record =
        summrise_record::Record::open_file(fx.hub_data().join("audit.db"), 8 * 1024 * 1024)
            .expect("the hub audit index opens");
    record
        .newest(1000)
        .expect("the hub audit index reads")
        .into_iter()
        .map(|row| serde_json::from_str(&row.json).expect("an audit row is JSON"))
        .collect()
}

/// The seeded control token's record id, by name (never its secret).
fn token_id_named(fx: &Fixture, name: &str) -> String {
    let text = std::fs::read_to_string(fx.hub_data().join("control/tokens.json"))
        .expect("the fixture tokens file exists");
    let records: Vec<Value> = serde_json::from_str(&text).expect("tokens.json is a JSON list");
    records
        .iter()
        .find(|record| record["name"] == name)
        .and_then(|record| record["id"].as_str())
        .unwrap_or_else(|| panic!("the fixture token {name} is in tokens.json"))
        .to_owned()
}

#[tokio::test]
async fn s4b_style_reader_joins_events_and_trace_and_sees_no_duplicate_rows() {
    let fx = Fixture::start().await;
    let (response, trace) = aggregate_call_to_node(&fx, 9).await;
    assert_state_ok(&response);
    assert_eq!(trace.len(), 32, "the trace is the 32-hex join key");

    // This is the read a journal fan-out test performs: read both event logs, locate the ingress
    // row by trace, and join the target pair on `call` / `id`.
    let hub_events = read_events(fx.hub_data());
    let node_events = read_events(fx.node_data());
    let ingress = ingress_rows(&hub_events);
    assert_eq!(ingress.len(), 1, "one ingress row for the one forward");
    let row = single_ingress(&hub_events, &trace, "mcp.aggregate", &fx.node_id, 200);
    assert_eq!(row["bytes"].as_u64(), Some(response.body.len() as u64));

    let (begin, end, id) = assert_target_pair(&node_events, &trace, Some(&fx.hub_id));
    assert_eq!(begin["call"], trace);
    assert_eq!(end["id"], id);
    assert_eq!(begin["tool"], "state.get");
    assert_eq!(end["ok"], true);

    // One-to-one and no second authorization row: one ingress row, one target pair, no hub pair.
    assert!(
        begins(&hub_events).is_empty(),
        "no hub target pair for a remote call"
    );
    assert_eq!(begins(&node_events).len(), 1);
    assert_eq!(
        node_events.iter().filter(|r| r["event"] == "end").count(),
        1
    );
    assert!(
        hub_events.iter().all(|row| row["kind"] != "mcp"),
        "the S4 `mcp` audit row lives in audit.db, not events.jsonl: {hub_events:?}"
    );

    // The real `/mcp` forward wrote exactly one `mcp` row into the hub audit index, joined to the
    // same ingress row and target pair by the shared 32-hex trace.
    let audit = hub_audit_rows(&fx);
    let mcp_rows: Vec<&Value> = audit.iter().filter(|row| row["kind"] == "mcp").collect();
    assert_eq!(mcp_rows.len(), 1, "one mcp audit row: {audit:?}");
    let row = mcp_rows[0];
    assert_eq!(row["device_id"], fx.node_id, "the wire id, not the peer id");
    assert_eq!(row["status"], 200);
    assert_eq!(row["tool"], "state.get");
    assert_eq!(
        row["trace"], trace,
        "the row joins the ingress row by trace"
    );
    assert_eq!(row["caller"], "client", "an AI client's token call");
    assert_eq!(
        row["token_id"],
        token_id_named(&fx, "fleet-all"),
        "the token record id, never its secret"
    );
    assert!(row.get("detail").is_none(), "a 200 call carries no detail");
    assert!(row.get("txn").is_none(), "no txn was attached");
    assert!(row.get("machine_seq").is_none(), "no machine seq was known");
    assert!(row["ts_ms"].as_u64().is_some(), "the row carries a moment");
    assert!(
        audit.iter().all(|row| row["kind"] != "denied"),
        "a successful call writes no denied row: {audit:?}"
    );

    // The event readers and trace join are exported from `common` for a future journal fan-out
    // file to reuse.
    assert_eq!(ingress_for_trace(&hub_events, &trace).len(), 1);
    assert_eq!(begin_for_trace(&node_events, &trace).len(), 1);
    assert_eq!(end_for_id(&node_events, id).len(), 1);
    assert_no_rows_for_trace(&hub_events, &node_events, &"00".repeat(16));
}
