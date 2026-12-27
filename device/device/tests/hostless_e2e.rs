#![cfg(unix)]
//! Slice-3 R-6 real-process hostless/direct e2e: three plain `summrise-device` processes on a real
//! broker + relay mesh, with **no** legacy `EntryMode::GroupHost` hub and no control store.
//!
//! What is real in this run (nothing here is simulated):
//! - three real device processes boot as normal local devices, so `http::serve` installs each
//!   hostless node from `<data>/group-hostless/v1/` and slice 3's direct-MCP target hooks;
//! - the in-process broker and relay are the real `summrise_mesh::broker::Broker` /
//!   `RelayServer`, the mesh sessions are real peer sessions between the processes, and each
//!   node's mesh registration is verified through the broker's `/lookup/<peer>` endpoint;
//! - the first member joins over a real broker lookup: the invite carries no direct addresses
//!   (asserted), so the joiner has no candidate and must resolve the creator through the broker;
//!   the third member's join is the regression guard for the hostless dial pool: its outbound
//!   sessions are client-only and publish no registration, so the broker keeps each device's
//!   served endpoint (a second registered session used to replace it with an unserved port and
//!   the next lookup timed out);
//! - a page call from B to A (`POST /api/group/mcp`, door `page`) and a fleet-token call through
//!   C's `/mcp/all` (door `fleet`, token minted by A and replicated) are one real mesh hop each;
//!   the target executes locally and writes its own group audit rows;
//! - then the creator/bootstrap process A is **stopped** (there was never a host process to begin
//!   with), C is restarted cold (empty candidate cache, same data/identity/port), and the same
//!   direct page + fleet calls from C to B still succeed — the page call must do a fresh real
//!   broker lookup;
//! - Activity (`GET /api/group/audit`) on C fans out over the members: B answers with its target
//!   audit rows, the stopped A is labelled unreachable, and the read is bounded (partial=true, no
//!   hang). Caller and target rows for one call collapse to the target row (page contract
//!   §2.4.3); each device's local row count is still reported in its member row.
//!
//! What is **not** claimed here (honest scope):
//! - the ~43 s long-deadline run and the N=16 Activity fanout are covered by the O10/slice-3
//!   unit/simulated suites, not by this three-process run;
//! - Activity to B is warm (C resolved B in the preceding page call); pure cold-fanout to a
//!   reachable peer (the 1.5 s per-peer budget vs the 8 s lookup bound) is a documented residual
//!   and is not asserted here;
//! - Windows execution is not part of this run (Unix only, like `group_e2e`).
//!
//! Evidence: run with
//! `SUMMRISE_CONSOLE_GRANT_KEY=48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd \
//!  cargo test -p summrise-device --test hostless_e2e -- --nocapture`
//! and save the output under `lf-evidence/hostless-design/e2e/`.

mod common;

use std::time::{Duration, Instant};

use common::hostless::HostlessCluster;
use common::{public_hex, tools_call, HttpResponse};
use serde_json::{json, Value};

const SEED_A: [u8; 32] = [0xa1; 32];
const SEED_B: [u8; 32] = [0xb2; 32];
const SEED_C: [u8; 32] = [0xc3; 32];
const ANCHOR_SEED: [u8; 32] = [0xd4; 32];

fn assert_ok(response: &HttpResponse, what: &str) -> Value {
    assert_eq!(
        response.status(),
        200,
        "{what} failed with HTTP {}: {}",
        response.status(),
        response.text()
    );
    response.json()
}

fn members(status: &Value) -> Vec<String> {
    status["members"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// One page-originated direct call (`POST /api/group/mcp`) from `caller` to `target`.
async fn page_call(
    cluster: &HostlessCluster,
    caller: &str,
    target: &str,
    id: u64,
) -> (HttpResponse, Duration) {
    let started = Instant::now();
    let response = cluster
        .post(
            caller,
            "/api/group/mcp",
            &json!({
                "device_id": target,
                "request": tools_call(id, "state.get", json!({})),
            }),
        )
        .await;
    (response, started.elapsed())
}

/// One fleet-token direct call (`POST /mcp/all`) on `caller`; the token scope names the target,
/// so the JSON-RPC request carries no `device` selector.
async fn fleet_call(
    cluster: &HostlessCluster,
    caller: &str,
    token: &str,
    id: u64,
) -> (HttpResponse, Duration) {
    let started = Instant::now();
    let response = cluster
        .fleet(caller, token, &tools_call(id, "state.get", json!({})))
        .await;
    (response, started.elapsed())
}

/// A readable direct-MCP success: HTTP 200 with a JSON-RPC `result` that is not an `isError` tool
/// result. (`/mcp/all` presents transport failures as MCP-readable HTTP-200 errors, so the body is
/// checked, not only the status.)
fn direct_ok(response: &HttpResponse) -> bool {
    if response.status() != 200 {
        return false;
    }
    let body = response.json();
    let Some(result) = body.get("result") else {
        return false;
    };
    result.get("isError").and_then(Value::as_bool) != Some(true)
}

/// Debug only: the broker's current registration candidates for one peer.
async fn broker_candidates(cluster: &HostlessCluster, id: &str) -> String {
    let url = format!(
        "{}/lookup/{}?now_ms={}",
        cluster.broker_url,
        id,
        common::now_ms()
    );
    match cluster.client.get(&url).send().await {
        Ok(response) => {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            format!("{status} {body}")
        }
        Err(error) => format!("request failed: {error}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_process_hostless_group_direct_calls_and_activity_survive_creator_stop() {
    let run_started = Instant::now();
    let mut cluster = HostlessCluster::start(&[("A", SEED_A), ("B", SEED_B), ("C", SEED_C)]).await;
    let a_id = public_hex(&SEED_A);
    let b_id = public_hex(&SEED_B);
    let c_id = public_hex(&SEED_C);
    let anchor_pubkey = public_hex(&ANCHOR_SEED);
    assert_eq!(cluster.node("A").id, a_id);
    eprintln!(
        "[hostless-e2e] phase 0: three real hostless nodes healthy + broker-registered after {:?}",
        run_started.elapsed()
    );

    // 0. Fresh plain nodes: hostless node installed, not joined, no legacy host/group config.
    for label in ["A", "B", "C"] {
        let status = assert_ok(
            &cluster.get(label, "/api/group/status").await,
            "fresh status",
        );
        assert_eq!(status["joined"], false, "{label} fresh status: {status}");
        assert_eq!(
            status["this_device_id"].as_str(),
            Some(cluster.node(label).id.as_str()),
            "{label} identity"
        );
        // A fresh hostless node reports the retired-legacy view with no old host config; it has
        // no legacy group and no host authority (join rows carry `legacy: null`).
        assert_eq!(
            status["legacy"]["host_config_present"], false,
            "{label} must have no legacy host group config: {status}"
        );
        assert_eq!(
            status["legacy"]["host_authority"], "retired",
            "{label} must not expose a live legacy host authority: {status}"
        );
        assert!(
            !cluster.node(label).data.join("group.json").exists(),
            "{label} has no legacy host group store"
        );
        assert!(
            !cluster.node(label).data.join("group-client.json").exists(),
            "{label} has no legacy group-client seed"
        );
    }

    // 1. A creates a real hostless group through the page API. There is no hub/control role.
    let created = assert_ok(
        &cluster
            .post(
                "A",
                "/api/group/create",
                &json!({ "name": "Alpha", "anchor_pubkey": anchor_pubkey }),
            )
            .await,
        "POST /api/group/create on A",
    );
    assert_eq!(created["joined"], true, "create status: {created}");
    let group_id = created["group"]["id"]
        .as_str()
        .expect("create status returns the group id")
        .to_owned();
    assert_eq!(
        created["admins"],
        json!([a_id.clone()]),
        "A is the sole admin: {created}"
    );
    assert_eq!(members(&created), vec![a_id.clone()]);
    assert!(
        !cluster.node("A").data.join("role.json").exists(),
        "A is a plain node, not a hub"
    );
    eprintln!(
        "[hostless-e2e] phase 1: A created hostless group {group_id} after {:?}",
        run_started.elapsed()
    );

    // 2. B joins over a real broker lookup: the invite carries no direct addresses, so B has no
    //    candidate to dial and must resolve A through the broker.
    let invite_b = assert_ok(
        &cluster.post("A", "/api/group/invite", &json!({})).await,
        "invite for B",
    );
    let hints_empty = invite_b["hints"]["peers"]
        .as_array()
        .map(|peers| {
            peers.iter().all(|peer| {
                peer["addresses"]
                    .as_array()
                    .is_none_or(|addresses| addresses.is_empty())
            })
        })
        .unwrap_or(false);
    assert!(
        hints_empty,
        "the invite must not leak direct addresses for the broker-lookup leg: {invite_b}"
    );
    let invite_token_b = invite_b["invite_token"]
        .as_str()
        .expect("invite token")
        .to_owned();
    let joined_b = assert_ok(
        &cluster
            .post(
                "B",
                "/api/group/join",
                &json!({ "invite": invite_token_b, "peers": [a_id.clone()] }),
            )
            .await,
        "POST /api/group/join on B",
    );
    assert_eq!(joined_b["joined"], true, "B join: {joined_b}");
    let status_a = assert_ok(
        &cluster.get("A", "/api/group/status").await,
        "A status after B",
    );
    assert!(
        members(&status_a).contains(&b_id),
        "A did not see B: {status_a}"
    );
    let status_b = assert_ok(&cluster.get("B", "/api/group/status").await, "B status");
    assert_eq!(status_b["joined"], true);
    assert_eq!(
        status_b["group"]["id"].as_str(),
        Some(group_id.as_str()),
        "B group id: {status_b}"
    );
    eprintln!(
        "[hostless-e2e] phase 2: B joined over real broker lookup and A sees it after {:?}",
        run_started.elapsed()
    );

    // 3. C joins the same way; wait until every member sees all three.
    let invite_c = assert_ok(
        &cluster.post("A", "/api/group/invite", &json!({})).await,
        "invite for C",
    );
    let invite_token_c = invite_c["invite_token"]
        .as_str()
        .expect("invite token")
        .to_owned();
    let join_c_resp = cluster
        .post(
            "C",
            "/api/group/join",
            &json!({ "invite": invite_token_c, "peers": [a_id.clone()] }),
        )
        .await;
    if join_c_resp.status() != 200 {
        // Broker registrations + process logs make a failed multi-member join diagnosable: a
        // registration replaced by an unserved session is visible here as a port that never
        // answers. (The fix: client-only dial sessions publish no registration.)
        panic!(
            "POST /api/group/join on C failed: HTTP {} {}\nbroker: A={} B={} C={}\nNODE LOGS:\n{}",
            join_c_resp.status(),
            join_c_resp.text(),
            broker_candidates(&cluster, &a_id).await,
            broker_candidates(&cluster, &b_id).await,
            broker_candidates(&cluster, &c_id).await,
            cluster.all_logs()
        );
    }
    let joined_c = assert_ok(&join_c_resp, "POST /api/group/join on C");
    assert_eq!(joined_c["joined"], true, "C join: {joined_c}");
    let expected_members = {
        let mut members = vec![a_id.clone(), b_id.clone(), c_id.clone()];
        members.sort();
        members
    };
    for label in ["A", "B", "C"] {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let status = assert_ok(
                &cluster.get(label, "/api/group/status").await,
                &format!("{label} status while converging"),
            );
            let mut ids = members(&status);
            ids.sort();
            if ids == expected_members {
                break;
            }
            if Instant::now() >= deadline {
                panic!("{label} did not converge to three members: {status}");
            }
            let _ = cluster
                .post(label, "/api/group/sync", &json!({ "wait_ms": 2000 }))
                .await;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }
    eprintln!(
        "[hostless-e2e] phase 3: C joined; all three members converged after {:?}",
        run_started.elapsed()
    );

    // 4. Direct page call B -> A over the real mesh: one hop, no host/relay process.
    let (page_to_a, page_to_a_ms) = page_call(&cluster, "B", &a_id, 1).await;
    assert!(
        direct_ok(&page_to_a),
        "B page call to A failed: HTTP {} {}",
        page_to_a.status(),
        page_to_a.text()
    );

    // The target A executed locally and wrote its own target audit row; B's Activity fanout sees
    // A reachable and the trace-joined row. B's local caller row for the same call collapses into
    // A's authoritative target row (page contract §2.4.3); B's own member row still counts it.
    let activity_b = {
        let started = Instant::now();
        let response = cluster.get("B", "/api/group/audit?limit=50").await;
        let body = assert_ok(&response, "B Activity after page call");
        (body, started.elapsed())
    };
    let activity_b_body = &activity_b.0;
    let lines_b = activity_b_body["lines"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let a_target_row_b = lines_b
        .iter()
        .find(|row| {
            row["role"] == "target"
                && row["target_device_id"].as_str() == Some(a_id.as_str())
                && row["caller_device_id"].as_str() == Some(b_id.as_str())
                && row["door"] == "page"
                && row["tool"] == "state.get"
        })
        .unwrap_or_else(|| {
            panic!("A's target audit row did not reach B's Activity: {activity_b_body}")
        });
    // Caller + target rows for one call collapse to the target row (design §6.7 / page contract
    // §2.4.3): B's local caller row pairs with A's authoritative target row on the same trace.
    let page_trace_b = a_target_row_b["trace"].as_str().unwrap_or("");
    assert!(
        !page_trace_b.is_empty(),
        "A's target row carries the call trace: {a_target_row_b}"
    );
    assert!(
        !lines_b.iter().any(|row| {
            row["role"] == "caller"
                && row["trace"].as_str() == Some(page_trace_b)
                && row["caller_device_id"].as_str() == Some(b_id.as_str())
                && row["target_device_id"].as_str() == Some(a_id.as_str())
        }),
        "one call must not appear as both caller and target row in Activity: {activity_b_body}"
    );
    let members_b = activity_b_body["members"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        members_b
            .iter()
            .any(|row| { row["id"].as_str() == Some(a_id.as_str()) && row["reachable"] == true }),
        "A should be reachable in B's Activity: {activity_b_body}"
    );
    assert!(
        members_b.iter().any(|row| {
            row["id"].as_str() == Some(b_id.as_str())
                && row["reachable"] == true
                && row["rows"].as_u64().unwrap_or(0) >= 1
        }),
        "B's local caller audit row should be counted in its Activity members: {activity_b_body}"
    );
    eprintln!(
        "[hostless-e2e] phase 4: page call B->A ok ({page_to_a_ms:?}); B Activity fanout ok ({:?}) after {:?}",
        activity_b.1, run_started.elapsed()
    );

    // 5. A mints a fleet token scoped to B; replicated to B and C; a fleet call through C's
    //    `/mcp/all` reaches B directly (door `fleet`).
    let minted = assert_ok(
        &cluster
            .post(
                "A",
                "/api/group/tokens",
                &json!({
                    "name": "e2e-fleet",
                    "device_ids": [b_id.clone()],
                    "tools": ["state.get"],
                    "allow_destructive": false,
                }),
            )
            .await,
        "mint fleet token on A",
    );
    let fleet_token = minted["token"].as_str().expect("minted token").to_owned();
    assert!(fleet_token.starts_with("srm_"), "token shape: {minted}");
    let token_record_id = minted["token_record"]["id"]
        .as_str()
        .expect("token record id")
        .to_owned();

    // Wait until the mint op has replicated to both C (caller validation) and B (target validation).
    let deadline = Instant::now() + Duration::from_secs(15);
    let fleet_before_ms = loop {
        let _ = cluster
            .post("B", "/api/group/sync", &json!({ "wait_ms": 2000 }))
            .await;
        let _ = cluster
            .post("C", "/api/group/sync", &json!({ "wait_ms": 2000 }))
            .await;
        let (response, elapsed) = fleet_call(&cluster, "C", &fleet_token, 2).await;
        if direct_ok(&response) {
            break elapsed;
        }
        if Instant::now() >= deadline {
            panic!(
                "fleet token did not replicate/route C -> B within 15 s: HTTP {} {}",
                response.status(),
                response.text()
            );
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    eprintln!(
        "[hostless-e2e] phase 5: fleet token replicated; C /mcp/all -> B ok ({fleet_before_ms:?}) after {:?}",
        run_started.elapsed()
    );

    // R3 hard contract on the real `/mcp/all` target: a fleet tools/call without the
    // X-Summrise-Client-* identity headers is refused `client_identity_required` with the missing
    // headers and next step, before any target work.
    {
        let anonymous = cluster
            .fleet_anonymous("C", &fleet_token, &tools_call(3, "state.get", json!({})))
            .await;
        assert_eq!(anonymous.status(), 200, "{}", anonymous.text());
        let body = anonymous.json();
        assert_eq!(body["result"]["isError"], true, "{body}");
        assert_eq!(
            body["result"]["structuredContent"]["code"], "client_identity_required",
            "{body}"
        );
        assert_eq!(
            body["result"]["structuredContent"]["missing"],
            json!(["X-Summrise-Client-Id", "X-Summrise-Client-Name"]),
            "{body}"
        );
        assert_eq!(
            body["result"]["structuredContent"]["next"]["action"], "configure_mcp_client",
            "{body}"
        );
    }

    // 6. Stop the creator/bootstrap process A: there is no host to fall back to (there never was).
    cluster.stop("A");
    assert!(!cluster.node_mut("A").is_running(), "A process is stopped");
    for label in ["B", "C"] {
        let status = assert_ok(
            &cluster.get(label, "/api/group/status").await,
            &format!("{label} status with A stopped"),
        );
        assert_eq!(status["joined"], true, "{label} still joined: {status}");
        let mut ids = members(&status);
        ids.sort();
        assert_eq!(
            ids, expected_members,
            "{label} membership is signed, not host-dependent: {status}"
        );
        assert!(
            status["legacy"].is_null(),
            "{label} status legacy: {status}"
        );
    }
    eprintln!(
        "[hostless-e2e] phase 6: creator A stopped; B and C still joined on signed membership after {:?}",
        run_started.elapsed()
    );

    // 7. Restart C cold (empty transport candidate cache; same data, identity and port). The
    //    hostless store, replicated token and audit rows survive the reboot.
    cluster.stop("C");
    assert!(!cluster.node_mut("C").is_running(), "C process is stopped");
    cluster.restart("C").await;
    let status_c = assert_ok(
        &cluster.get("C", "/api/group/status").await,
        "C status after restart",
    );
    assert_eq!(status_c["joined"], true, "C rejoined from disk: {status_c}");
    eprintln!(
        "[hostless-e2e] phase 7: C restarted cold and rejoined from disk after {:?}",
        run_started.elapsed()
    );
    let node_doc: Value = serde_json::from_slice(
        &std::fs::read(cluster.node("C").store_dir().join("node.json")).expect("C node.json"),
    )
    .expect("C node.json is JSON");
    let hints_have_no_addresses = node_doc["hints"]
        .as_array()
        .map(|hints| {
            hints.iter().all(|hint| {
                hint["addresses"]
                    .as_array()
                    .is_none_or(|addresses| addresses.is_empty())
            })
        })
        .unwrap_or(true);
    assert!(
        hints_have_no_addresses,
        "C must have no direct address hints, so the cold call needs a broker lookup: {node_doc}"
    );

    // 8. Creator A is stopped. C's first call to B is a cold real broker lookup + direct hop.
    let (cold_page, cold_page_ms) = page_call(&cluster, "C", &b_id, 11).await;
    assert!(
        direct_ok(&cold_page),
        "cold page call C -> B with A stopped failed: HTTP {} {}",
        cold_page.status(),
        cold_page.text()
    );
    assert!(
        cold_page_ms < Duration::from_secs(15),
        "cold page call took {cold_page_ms:?}, expected a bounded broker lookup + hop"
    );
    let (cold_fleet, cold_fleet_ms) = fleet_call(&cluster, "C", &fleet_token, 12).await;
    assert!(
        direct_ok(&cold_fleet),
        "cold fleet call C -> B with A stopped failed: HTTP {} {}",
        cold_fleet.status(),
        cold_fleet.text()
    );
    assert!(
        cold_fleet_ms < Duration::from_secs(15),
        "cold fleet call took {cold_fleet_ms:?}"
    );
    eprintln!(
        "[hostless-e2e] phase 8: after A stopped, cold page C->B {cold_page_ms:?}, cold fleet C->B {cold_fleet_ms:?} (run {:?})",
        run_started.elapsed()
    );

    // 9. Activity on C fans out over the members: B answers with rows, stopped A is labelled
    //    unreachable, and the read is bounded (overall fanout window 5 s + local work).
    let activity_c_started = Instant::now();
    let activity_c_resp = cluster.get("C", "/api/group/audit?limit=50").await;
    let activity_c_elapsed = activity_c_started.elapsed();
    let activity_c = assert_ok(&activity_c_resp, "Activity on C with A stopped");
    assert!(
        activity_c_elapsed < Duration::from_secs(10),
        "Activity with one stopped member took {activity_c_elapsed:?}; expected bounded"
    );
    assert_eq!(
        activity_c["partial"], true,
        "Activity must be partial with A stopped: {activity_c}"
    );
    let members_c = activity_c["members"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let b_row = members_c
        .iter()
        .find(|row| row["id"].as_str() == Some(b_id.as_str()))
        .unwrap_or_else(|| panic!("B missing from Activity members: {activity_c}"));
    assert_eq!(
        b_row["reachable"], true,
        "B should answer Activity: {activity_c}"
    );
    assert!(
        b_row["rows"].as_u64().unwrap_or(0) >= 1,
        "B should report target audit rows: {activity_c}"
    );
    let a_row = members_c
        .iter()
        .find(|row| row["id"].as_str() == Some(a_id.as_str()))
        .unwrap_or_else(|| panic!("A missing from Activity members: {activity_c}"));
    assert_eq!(
        a_row["reachable"], false,
        "stopped A must be unreachable: {activity_c}"
    );
    assert!(
        matches!(
            a_row["error"].as_str(),
            Some("unreachable" | "timeout" | "no_peer_route" | "target_unreachable" | "not_synced")
        ),
        "stopped A should carry a bounded transport error: {a_row}"
    );
    let lines_c = activity_c["lines"].as_array().cloned().unwrap_or_default();
    assert!(
        lines_c.iter().any(|row| {
            row["role"] == "target"
                && row["target_device_id"].as_str() == Some(b_id.as_str())
                && row["caller_device_id"].as_str() == Some(c_id.as_str())
                && row["door"] == "page"
                && row["tool"] == "state.get"
        }),
        "B's target row for the cold page call missing from C's Activity: {activity_c}"
    );
    let fleet_target_row_c = lines_c
        .iter()
        .find(|row| {
            row["role"] == "target"
                && row["target_device_id"].as_str() == Some(b_id.as_str())
                && row["caller_device_id"].as_str() == Some(c_id.as_str())
                && row["door"] == "fleet"
                && row["credential_kind"] == "fleet_token"
                && row["token_id"].as_str() == Some(token_record_id.as_str())
        })
        .unwrap_or_else(|| {
            panic!("B's target row for the cold fleet call missing from C's Activity: {activity_c}")
        });
    // C's local caller rows pair with B's authoritative target rows on the same trace, so the
    // merged Activity collapses each pair to the target row (page contract §2.4.3). C's local
    // rows still count in its own member row.
    let cold_page_trace = lines_c
        .iter()
        .find(|row| {
            row["role"] == "target"
                && row["target_device_id"].as_str() == Some(b_id.as_str())
                && row["caller_device_id"].as_str() == Some(c_id.as_str())
                && row["door"] == "page"
                && row["tool"] == "state.get"
        })
        .and_then(|row| row["trace"].as_str())
        .unwrap_or("");
    let cold_fleet_trace = fleet_target_row_c["trace"].as_str().unwrap_or("");
    assert!(
        !cold_page_trace.is_empty() && !cold_fleet_trace.is_empty(),
        "cold call target rows must carry their traces: {activity_c}"
    );
    assert!(
        !lines_c.iter().any(|row| {
            row["role"] == "caller"
                && row["caller_device_id"].as_str() == Some(c_id.as_str())
                && row["target_device_id"].as_str() == Some(b_id.as_str())
                && row["trace"].as_str() == Some(cold_page_trace)
        }),
        "the cold page call must collapse to B's target row: {activity_c}"
    );
    assert!(
        !lines_c.iter().any(|row| {
            row["role"] == "caller"
                && row["caller_device_id"].as_str() == Some(c_id.as_str())
                && row["target_device_id"].as_str() == Some(b_id.as_str())
                && row["trace"].as_str() == Some(cold_fleet_trace)
        }),
        "the cold fleet call must collapse to B's target row: {activity_c}"
    );
    assert!(
        members_c.iter().any(|row| {
            row["id"].as_str() == Some(c_id.as_str())
                && row["reachable"] == true
                && row["rows"].as_u64().unwrap_or(0) >= 2
        }),
        "C's local caller audit rows should be counted in its Activity members: {activity_c}"
    );
    // No target row can come from the stopped creator: its audit store is unreachable.
    assert!(
        !lines_c.iter().any(|row| {
            row["role"] == "target" && row["target_device_id"].as_str() == Some(a_id.as_str())
        }),
        "stopped A's target rows must not appear: {activity_c}"
    );

    // 10. Record the real-vs-simulated facts of this run for the evidence log.
    let runtime_ms = run_started.elapsed().as_millis() as u64;
    let summary = json!({
        "real_processes": 3,
        "host_process": false,
        "legacy_group_host": false,
        "real_broker_and_relay": true,
        "broker_lookup_legs": [
            "B join.fetch (invite hints carried no direct addresses)",
            "C join.fetch (invite hints carried no direct addresses)",
            "C cold page call to B after restart (C node.json hints carry no addresses)",
        ],
        "real_mesh_hop": "C -> B page + fleet direct after A stopped; B -> A page before stop",
        "target_audit_rows": {
            "a_target_rows_seen_by_b_activity": lines_b.iter().filter(|row| row["role"] == "target").count(),
            "b_target_rows_seen_by_c_activity": lines_c.iter().filter(|row| row["role"] == "target" && row["target_device_id"] == b_id).count(),
        },
        "timings_ms": {
            "total_run": runtime_ms,
            "page_b_to_a_before_stop": page_to_a_ms.as_millis() as u64,
            "fleet_c_to_b_before_stop": fleet_before_ms.as_millis() as u64,
            "cold_page_c_to_b_after_a_stopped": cold_page_ms.as_millis() as u64,
            "cold_fleet_c_to_b_after_a_stopped": cold_fleet_ms.as_millis() as u64,
            "activity_c_with_a_stopped": activity_c_elapsed.as_millis() as u64,
            "activity_b_before_stop": activity_b.1.as_millis() as u64,
        },
        "activity": {
            "partial": activity_c["partial"],
            "members": members_c,
            "line_count": lines_c.len(),
            "caller_rows_collapsed_to_target": true,
        },
        "not_claimed_in_this_run": [
            "43 s long-deadline budget (covered by O10/slice-3 suites)",
            "N=16 Activity fanout (covered by the 16-member unit/simulated test)",
            "pure cold Activity fanout to a reachable peer (B is warm from the preceding page call; 1.5 s per-peer vs 8 s lookup bound remains a residual)",
            "Windows execution",
        ],
    });
    println!("HOSTLESS_E2E_RESULT {}", summary);
}
