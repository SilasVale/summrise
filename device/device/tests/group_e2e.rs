#![cfg(unix)]
//! Slice-2 real-process group e2e: the hub boots as the group host (`EntryMode::GroupHost`),
//! node B boots as a member seeded with the explicit group address (`group-client.json`), and
//! the real mesh broker/relay carry the page remote-MCP and local `/mcp/all` gateway calls.
//!
//! This proves the production wiring the unit tests keep mocked:
//! - the hub entry opens and installs the real `GroupHost` with the real `GroupMcpHookImpl` over
//!   the same `McpState`/control/audit index the MCP doors use;
//! - node B's `/api/group/status` dials the host over the group RPC and reads `joined:true`;
//! - node B's page remote call (`POST /api/group/mcp`) is authorized by its mesh peer, resolved
//!   by the host (wire id and unique name), minted as an exact-tool child grant, routed to node B
//!   through the broker and admitted by node B's target admission; the host writes one
//!   `group.mcp.call` ingress row and one `mcp` audit row (`caller: console`, `token_id` absent,
//!   `actor: group:<caller wire>`) joined by trace to the target's begin/end pair;
//! - an unknown target collapses to the closed 404 `unknown_device` with a `denied` audit row and
//!   no ingress/target/dial; a non-static tool is a JSON-RPC `-32601` with no dial;
//! - node B's `/mcp/all` gateway forwards the fleet token (never naming a top-level device); the
//!   host's aggregate validates it, selects the target from the token scope when the JSON-RPC
//!   `arguments.device` is omitted, and the host `mcp` row carries `caller: client`, the token id
//!   and `actor: gateway:<gateway wire>`; the host's own local page and `/mcp/all` gateway take the
//!   same host-hook path;
//! - stopping the hub turns node B's bounded status into `200 {joined:true, reachable:false,
//!   cached:true}` (cached facts, no hang) and a Fleet read into `503 host_unreachable`.

mod common;

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use common::*;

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

async fn capture(response: reqwest::Response) -> HttpResponse {
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.bytes().await.expect("the response body reads");
    HttpResponse {
        status,
        headers,
        body: body.to_vec(),
    }
}

async fn node_get(fx: &Fixture, path: &str) -> HttpResponse {
    capture(
        fx.client()
            .get(format!("{}{path}", fx.node_url))
            .header("origin", fx.node_url.clone())
            .send()
            .await
            .unwrap_or_else(|error| panic!("GET {path} on node B failed: {error}")),
    )
    .await
}

async fn node_post(fx: &Fixture, path: &str, body: &Value) -> HttpResponse {
    capture(
        fx.client()
            .post(format!("{}{path}", fx.node_url))
            .header("origin", fx.node_url.clone())
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap_or_else(|error| panic!("POST {path} on node B failed: {error}")),
    )
    .await
}

async fn hub_local_post(fx: &Fixture, path: &str, body: &Value) -> HttpResponse {
    capture(
        fx.client()
            .post(format!("{}{path}", fx.hub_local_url))
            .header("origin", fx.hub_local_url.clone())
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("POST {path} on the hub local listener failed: {error}")
            }),
    )
    .await
}

async fn node_gateway(fx: &Fixture, token: &str, request: &Value) -> HttpResponse {
    capture(
        fx.client()
            .post(format!("{}/mcp/all", fx.node_url))
            .header("authorization", format!("Bearer {token}"))
            .header("x-summrise-client-id", "group-e2e-node")
            .header("x-summrise-client-name", "Group e2e node")
            .header("x-summrise-client-version", "0.1.0")
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .body(request.to_string())
            .send()
            .await
            .expect("POST /mcp/all on node B"),
    )
    .await
}

/// `POST /mcp/all` on the local listener with NO identity headers (the hard-contract refusal test).
async fn node_gateway_anonymous(fx: &Fixture, token: &str, request: &Value) -> HttpResponse {
    capture(
        fx.client()
            .post(format!("{}/mcp/all", fx.node_url))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .body(request.to_string())
            .send()
            .await
            .expect("POST /mcp/all on node B"),
    )
    .await
}

async fn hub_gateway(fx: &Fixture, token: &str, request: &Value) -> HttpResponse {
    capture(
        fx.client()
            .post(format!("{}/mcp/all", fx.hub_local_url))
            .header("authorization", format!("Bearer {token}"))
            .header("x-summrise-client-id", "group-e2e-hub")
            .header("x-summrise-client-name", "Group e2e hub")
            .header("x-summrise-client-version", "0.1.0")
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .body(request.to_string())
            .send()
            .await
            .expect("POST /mcp/all on the hub local listener"),
    )
    .await
}

/// Wait until `n` group-MCP ingress rows exist on the hub and return them.
async fn wait_ingress(fx: &Fixture, n: usize) -> Vec<Value> {
    wait_until("the group MCP ingress rows", || {
        ingress_rows(&fx.hub_events()).len() >= n
    })
    .await;
    let rows = ingress_rows(&fx.hub_events());
    assert!(rows.len() >= n, "expected {n} ingress rows, got {rows:?}");
    rows
}

/// Wait until the target wrote its begin/end pair for `trace` and assert the pair.
async fn wait_target_pair(fx: &Fixture, trace: &str) -> (Value, Value) {
    wait_until("the target's begin/end pair", || {
        let events = fx.node_events();
        let begins = begin_for_trace(&events, trace);
        !begins.is_empty()
            && begins.iter().all(|begin| {
                begin["id"]
                    .as_u64()
                    .is_some_and(|id| !end_for_id(&events, id).is_empty())
            })
    })
    .await;
    let events = fx.node_events();
    let (begin, end, _) = assert_target_pair(&events, trace, Some(&fx.hub_id));
    (begin.clone(), end.clone())
}

/// Wait until the hub audit index holds `n` `mcp` rows and return them (newest first).
async fn wait_mcp_rows(fx: &Fixture, n: usize) -> Vec<Value> {
    wait_until("the hub mcp audit rows", || {
        hub_audit_rows(fx)
            .iter()
            .filter(|row| row["kind"] == "mcp")
            .count()
            >= n
    })
    .await;
    let audit = hub_audit_rows(fx);
    let rows: Vec<Value> = audit
        .iter()
        .filter(|row| row["kind"] == "mcp")
        .cloned()
        .collect();
    assert!(rows.len() >= n, "expected {n} mcp rows, got {rows:?}");
    rows
}

fn row_for_trace<'a>(rows: &'a [Value], trace: &str) -> &'a Value {
    rows.iter()
        .find(|row| row["trace"] == trace)
        .unwrap_or_else(|| panic!("no row for trace {trace}: {rows:?}"))
}

#[tokio::test]
async fn the_group_host_routes_page_and_gateway_calls_over_the_real_mesh() {
    let mut fx = Fixture::start_in_group().await;

    // ── The member's real status over the group RPC ────────────────────────────────────────────
    let status = node_get(&fx, "/api/group/status").await;
    assert_eq!(status.status(), 200, "status: {}", status.text());
    let body = status.json();
    assert_eq!(body["joined"], true, "node B joined: {body}");
    assert_eq!(body["reachable"], true, "the host answered: {body}");
    assert_eq!(body["role"], "member", "node B is a member: {body}");
    assert_eq!(body["host_peer_id"], fx.hub_id.as_str(), "{body}");
    assert_eq!(body["group"]["host"], fx.hub_id.as_str(), "{body}");
    assert_eq!(body["group"]["id"], fx.workspace_hex.as_str(), "{body}");
    assert_eq!(
        body["group"]["this_device_id"],
        fx.node_id.as_str(),
        "{body}"
    );
    let machine_ids: Vec<&str> = body["group"]["members"]
        .as_array()
        .expect("group.members is an array")
        .iter()
        .filter_map(|machine| machine["id"].as_str())
        .collect();
    assert!(
        machine_ids.contains(&fx.hub_id.as_str()) && machine_ids.contains(&fx.node_id.as_str()),
        "the group lists the hub and node B: {body}"
    );
    assert_eq!(
        body["mcp"]["local"],
        format!("{}/mcp", fx.node_url),
        "{body}"
    );
    assert_eq!(
        body["mcp"]["group"],
        format!("{}/mcp/all", fx.node_url),
        "{body}"
    );

    // ── A page remote call to node B (wire id): host resolves, mints child grant, routes ──────
    let answer = node_post(
        &fx,
        "/api/group/mcp",
        &json!({
            "device_id": fx.node_id,
            "request": tools_call(1, "state.get", json!({})),
        }),
    )
    .await;
    assert_eq!(answer.status(), 200, "page call: {}", answer.text());
    assert_state_ok(&answer);
    let ingresses = wait_ingress(&fx, 1).await;
    let first = ingresses[0].clone();
    let trace = first["trace"]
        .as_str()
        .expect("an ingress trace")
        .to_owned();
    assert_eq!(first["route"], "group.mcp.call", "{first}");
    assert_eq!(first["target"], fx.node_id.as_str(), "{first}");
    assert_eq!(first["status"], 200, "{first}");
    let (begin, end) = wait_target_pair(&fx, &trace).await;
    assert_eq!(begin["tool"], "state.get", "{begin}");
    assert_eq!(end["ok"], true, "{end}");
    let mcp_rows = wait_mcp_rows(&fx, 1).await;
    let page_row = row_for_trace(&mcp_rows, &trace).clone();
    assert_eq!(page_row["device_id"], fx.node_id.as_str(), "{page_row}");
    assert_eq!(page_row["status"], 200, "{page_row}");
    assert_eq!(page_row["tool"], "state.get", "{page_row}");
    assert_eq!(page_row["caller"], "console", "{page_row}");
    assert!(
        page_row["token_id"].is_null(),
        "a page call carries no token id: {page_row}"
    );
    assert_eq!(
        page_row["actor"],
        format!("group:{}", fx.node_id),
        "the host audit row names the member wire as the actor: {page_row}"
    );

    // ── A page remote call by the target's unique name resolves to the same node ──────────────
    let answer = node_post(
        &fx,
        "/api/group/mcp",
        &json!({
            "device_id": "node-b",
            "request": tools_call(2, "state.get", json!({})),
        }),
    )
    .await;
    assert_eq!(answer.status(), 200, "page call by name: {}", answer.text());
    assert_state_ok(&answer);
    let ingresses = wait_ingress(&fx, 2).await;
    let name_ingress = ingresses
        .iter()
        .find(|row| row["trace"].as_str() != Some(trace.as_str()))
        .expect("a second ingress row")
        .clone();
    let name_trace = name_ingress["trace"].as_str().unwrap().to_owned();
    assert_eq!(name_ingress["route"], "group.mcp.call", "{name_ingress}");
    assert_eq!(
        name_ingress["target"],
        fx.node_id.as_str(),
        "{name_ingress}"
    );
    wait_target_pair(&fx, &name_trace).await;
    let mcp_rows = wait_mcp_rows(&fx, 2).await;
    let name_row = row_for_trace(&mcp_rows, &name_trace).clone();
    assert_eq!(name_row["device_id"], fx.node_id.as_str(), "{name_row}");
    assert_eq!(name_row["caller"], "console", "{name_row}");
    assert_eq!(
        name_row["actor"],
        format!("group:{}", fx.node_id),
        "{name_row}"
    );

    // ── A page remote call to the hub itself runs in-process (no dial, no target pair) ────────
    let answer = node_post(
        &fx,
        "/api/group/mcp",
        &json!({
            "device_id": fx.hub_id,
            "request": tools_call(3, "state.get", json!({})),
        }),
    )
    .await;
    assert_eq!(answer.status(), 200, "self page call: {}", answer.text());
    assert_state_ok(&answer);
    let ingresses = wait_ingress(&fx, 3).await;
    let self_ingress = ingresses
        .iter()
        .find(|row| {
            row["trace"].as_str() != Some(trace.as_str())
                && row["trace"].as_str() != Some(name_trace.as_str())
        })
        .expect("the self ingress row")
        .clone();
    let self_trace = self_ingress["trace"].as_str().unwrap().to_owned();
    assert_eq!(self_ingress["route"], "group.mcp.call", "{self_ingress}");
    assert_eq!(self_ingress["target"], fx.hub_id.as_str(), "{self_ingress}");
    let mcp_rows = wait_mcp_rows(&fx, 3).await;
    let self_row = row_for_trace(&mcp_rows, &self_trace).clone();
    assert_eq!(self_row["device_id"], fx.hub_id.as_str(), "{self_row}");
    assert_eq!(self_row["status"], 200, "{self_row}");
    assert_eq!(self_row["caller"], "console", "{self_row}");
    assert_eq!(
        self_row["actor"],
        format!("group:{}", fx.node_id),
        "{self_row}"
    );
    assert!(
        begin_for_trace(&fx.node_events(), &self_trace).is_empty(),
        "a self target never dials node B"
    );

    // ── Anti-oracle: an unknown target is the closed 404 and writes a denied row, no dial ─────
    let ingresses_before = ingress_rows(&fx.hub_events()).len();
    let begins_before = begins(&fx.node_events()).len();
    let unknown = "ab".repeat(32);
    let answer = node_post(
        &fx,
        "/api/group/mcp",
        &json!({
            "device_id": unknown,
            "request": tools_call(4, "state.get", json!({})),
        }),
    )
    .await;
    assert_eq!(
        answer.status(),
        404,
        "an unknown target collapses to 404: {}",
        answer.text()
    );
    let body = answer.json();
    assert_eq!(
        body["error"]["code"], "unknown_device",
        "the closed target code: {body}"
    );
    assert_eq!(
        ingress_rows(&fx.hub_events()).len(),
        ingresses_before,
        "an unknown target never starts a forward attempt"
    );
    assert_eq!(
        begins(&fx.node_events()).len(),
        begins_before,
        "an unknown target never reaches node B admission"
    );
    wait_until("the unknown-target denied row", || {
        hub_audit_rows(&fx).iter().any(|row| {
            row["kind"] == "denied"
                && row["detail"] == "unknown_device"
                && row["caller"] == "console"
                && row["actor"] == format!("group:{}", fx.node_id)
        })
    })
    .await;

    // ── A non-static tool is a JSON-RPC error with no grant, no dial and no ingress row ───────
    let ingresses_before = ingress_rows(&fx.hub_events()).len();
    let begins_before = begins(&fx.node_events()).len();
    let answer = node_post(
        &fx,
        "/api/group/mcp",
        &json!({
            "device_id": fx.node_id,
            "request": tools_call(5, "definitely_not_a_summrise_tool", json!({})),
        }),
    )
    .await;
    assert_eq!(answer.status(), 200, "{}", answer.text());
    let body = answer.json();
    assert_eq!(body["error"]["code"], -32601, "{body}");
    assert_eq!(
        ingress_rows(&fx.hub_events()).len(),
        ingresses_before,
        "a refused tool never starts a forward attempt"
    );
    assert_eq!(
        begins(&fx.node_events()).len(),
        begins_before,
        "a refused tool never reaches node B admission"
    );
    wait_until("the unknown-tool denied row", || {
        hub_audit_rows(&fx).iter().any(|row| {
            row["kind"] == "denied"
                && row["detail"] == "unknown_tool"
                && row["caller"] == "console"
                && row["actor"] == format!("group:{}", fx.node_id)
        })
    })
    .await;

    // ── Node B's /mcp/all fleet-token gateway: the token is the authority, the host the resolver ─
    // The token reaches only node B and the JSON-RPC request names no `device`: the aggregate
    // resolves the one device in the token's scope, so the group wrapper never invents a device.
    let answer = node_gateway(
        &fx,
        &fx.fleet_b_only,
        &tools_call(6, "state.get", json!({})),
    )
    .await;
    assert_eq!(answer.status(), 200, "node gateway: {}", answer.text());
    assert_state_ok(&answer);
    let ingresses = wait_ingress(&fx, 4).await;
    let page_traces = [trace.clone(), name_trace.clone(), self_trace.clone()];
    let gateway_ingress = ingresses
        .iter()
        .find(|row| {
            row["trace"]
                .as_str()
                .is_some_and(|row_trace| !page_traces.iter().any(|seen| seen == row_trace))
        })
        .expect("the gateway ingress row")
        .clone();
    let gateway_trace = gateway_ingress["trace"]
        .as_str()
        .expect("a gateway trace")
        .to_owned();
    assert_eq!(
        gateway_ingress["route"], "mcp.aggregate",
        "{gateway_ingress}"
    );
    assert_eq!(
        gateway_ingress["target"],
        fx.node_id.as_str(),
        "the aggregate resolved node B from the token scope: {gateway_ingress}"
    );
    assert_eq!(gateway_ingress["status"], 200, "{gateway_ingress}");
    let (begin, _) = wait_target_pair(&fx, &gateway_trace).await;
    assert_eq!(begin["tool"], "state.get", "{begin}");
    let mcp_rows = wait_mcp_rows(&fx, 4).await;
    let gateway_row = row_for_trace(&mcp_rows, &gateway_trace).clone();
    assert_eq!(
        gateway_row["device_id"],
        fx.node_id.as_str(),
        "{gateway_row}"
    );
    assert_eq!(gateway_row["status"], 200, "{gateway_row}");
    assert_eq!(gateway_row["tool"], "state.get", "{gateway_row}");
    assert_eq!(gateway_row["caller"], "client", "{gateway_row}");
    assert!(
        gateway_row["token_id"].is_string(),
        "a token gateway row names the token record id: {gateway_row}"
    );
    assert_eq!(
        gateway_row["actor"],
        format!("gateway:{}", fx.node_id),
        "the host audit row names the gateway wire as the actor: {gateway_row}"
    );

    // ── Node B's /mcp/all with an explicit JSON-RPC device (fleet scope over both machines) ────
    let answer = node_gateway(
        &fx,
        &fx.fleet_token,
        &tools_call(7, "state.get", json!({"device": fx.node_id})),
    )
    .await;
    assert_eq!(
        answer.status(),
        200,
        "node gateway explicit device: {}",
        answer.text()
    );
    assert_state_ok(&answer);
    wait_ingress(&fx, 5).await;
    wait_mcp_rows(&fx, 5).await;

    // ── The host's own local page and /mcp/all take the same host-hook path ────────────────────
    let answer = hub_local_post(
        &fx,
        "/api/group/mcp",
        &json!({
            "device_id": fx.node_id,
            "request": tools_call(8, "state.get", json!({})),
        }),
    )
    .await;
    assert_eq!(
        answer.status(),
        200,
        "hub local page call: {}",
        answer.text()
    );
    assert_state_ok(&answer);
    wait_ingress(&fx, 6).await;
    wait_mcp_rows(&fx, 6).await;
    let hub_events = fx.hub_events();
    let local_trace = ingress_rows(&hub_events)
        .iter()
        .filter(|row| {
            hub_audit_rows(&fx).iter().any(|audit| {
                audit["kind"] == "mcp"
                    && audit["trace"] == row["trace"]
                    && audit["actor"] == format!("group:{}", fx.hub_id)
                    && audit["caller"] == "console"
            })
        })
        .map(|row| row["trace"].as_str().unwrap().to_owned())
        .next()
        .expect("the hub local page call's ingress row");
    wait_target_pair(&fx, &local_trace).await;
    let mcp_rows = wait_mcp_rows(&fx, 6).await;
    let local_row = row_for_trace(&mcp_rows, &local_trace).clone();
    assert_eq!(
        local_row["actor"],
        format!("group:{}", fx.hub_id),
        "{local_row}"
    );
    assert_eq!(local_row["caller"], "console", "{local_row}");
    assert!(local_row["token_id"].is_null(), "{local_row}");

    let answer = hub_gateway(
        &fx,
        &fx.fleet_token,
        &tools_call(9, "state.get", json!({"device": fx.node_id})),
    )
    .await;
    assert_eq!(answer.status(), 200, "hub local gateway: {}", answer.text());
    assert_state_ok(&answer);
    wait_ingress(&fx, 7).await;
    wait_mcp_rows(&fx, 7).await;
    let gateway_trace_hub = ingress_rows(&fx.hub_events())
        .iter()
        .filter(|row| {
            hub_audit_rows(&fx).iter().any(|audit| {
                audit["kind"] == "mcp"
                    && audit["trace"] == row["trace"]
                    && audit["actor"] == format!("gateway:{}", fx.hub_id)
            })
        })
        .map(|row| row["trace"].as_str().unwrap().to_owned())
        .next()
        .expect("the hub local gateway's ingress row");
    wait_target_pair(&fx, &gateway_trace_hub).await;
    let mcp_rows = wait_mcp_rows(&fx, 7).await;
    let hub_gateway_row = row_for_trace(&mcp_rows, &gateway_trace_hub).clone();
    assert_eq!(
        hub_gateway_row["actor"],
        format!("gateway:{}", fx.hub_id),
        "{hub_gateway_row}"
    );
    assert_eq!(hub_gateway_row["caller"], "client", "{hub_gateway_row}");
    assert!(hub_gateway_row["token_id"].is_string(), "{hub_gateway_row}");

    // No raw token or page credential ever landed in the audit index or the event logs.
    let audit_text = serde_json::to_string(&hub_audit_rows(&fx)).expect("audit rows serialize");
    let hub_events_text = serde_json::to_string(&fx.hub_events()).expect("events serialize");
    for secret in [&fx.fleet_token, &fx.fleet_b_only, &fx.node_token] {
        assert!(
            !audit_text.contains(secret) && !hub_events_text.contains(secret),
            "a raw token reached the audit log or events"
        );
    }

    // ── R3 hard contract on `/mcp/all`: with no `X-Summrise-Client-*` identity headers, the fleet
    //    tools/call is refused `client_identity_required` before any target work. The gateway's
    //    stamped contract marker travels through the group op and the aggregate to the target.
    let anonymous = node_gateway_anonymous(
        &fx,
        &fx.fleet_b_only,
        &tools_call(10, "state.get", json!({})),
    )
    .await;
    assert_eq!(anonymous.status(), 200, "{}", anonymous.text());
    let anonymous = anonymous.json();
    assert_eq!(anonymous["result"]["isError"], true, "{anonymous}");
    assert_eq!(
        anonymous["result"]["structuredContent"]["code"], "client_identity_required",
        "{anonymous}"
    );
    assert_eq!(
        anonymous["result"]["structuredContent"]["missing"],
        json!(["X-Summrise-Client-Id", "X-Summrise-Client-Name"]),
        "{anonymous}"
    );
    assert_eq!(
        anonymous["result"]["structuredContent"]["next"]["action"], "configure_mcp_client",
        "{anonymous}"
    );

    // ── Host down: the member's bounded status is the cached unreachable shape ─────────────────
    fx.stop_hub().await;
    let started = Instant::now();
    let status = node_get(&fx, "/api/group/status").await;
    let elapsed = started.elapsed();
    assert_eq!(status.status(), 200, "host-down status: {}", status.text());
    assert!(
        elapsed < Duration::from_secs(7),
        "the host-down status is bounded (READ_BUDGET 5 s + 2 s process margin), took {elapsed:?}"
    );
    let body = status.json();
    assert_eq!(body["joined"], true, "cached membership survives: {body}");
    assert_eq!(body["reachable"], false, "the host is down: {body}");
    assert_eq!(body["cached"], true, "cached facts only: {body}");
    assert_eq!(body["host_peer_id"], fx.hub_id.as_str(), "{body}");
    assert_eq!(body["role"], "member", "{body}");
    assert_eq!(body["group"]["host"], fx.hub_id.as_str(), "{body}");
    assert_eq!(body["group"]["role"], "member", "{body}");
    assert_eq!(body["group"]["name"], "Local", "{body}");
    assert_eq!(
        body["group"]["members"],
        json!([]),
        "members are not invented while the host is down: {body}"
    );

    let started = Instant::now();
    let fleet = node_get(&fx, "/api/group/fleet").await;
    assert!(
        started.elapsed() < Duration::from_secs(7),
        "a host-down Fleet read is bounded by the read budget (5 s + 2 s margin)"
    );
    assert_eq!(fleet.status(), 503, "host-down fleet: {}", fleet.text());
    assert_eq!(
        fleet.json()["error"]["code"],
        "host_unreachable",
        "{}",
        fleet.text()
    );
}
