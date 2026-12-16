//! The hub entry's control mount, driven through the real loopback door: one gate, one ingress
//! row per dispatched request, the pre-auth bootstrap row, and the control role's real state.

use super::*;
use crate::entry::test_support::{self, ControlDoor};
use ed25519_dalek::{Signer as _, SigningKey};
use serde_json::{json, Value};
use summrise_protocol::principal::Role;

fn status_code(answer: &str) -> u16 {
    test_support::status(answer)
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("no status line: {answer:?}"))
}

fn body_json(answer: &str) -> Value {
    serde_json::from_str(test_support::body(answer))
        .unwrap_or_else(|error| panic!("not JSON ({error}): {answer:?}"))
}

fn ingress(door: &ControlDoor) -> Vec<Value> {
    door.audit_rows()
        .into_iter()
        .filter(|row| row["kind"] == "entry_route")
        .collect()
}

/// Assert one dispatched call wrote exactly one ingress row for `route`/`status`, and return the
/// answer and the number of ingress rows now recorded.
async fn call_expecting_ingress(
    door: &ControlDoor,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: &str,
    route: &str,
    status: u16,
) -> (String, usize) {
    let before = ingress(door).len();
    let answer = door.call(method, path, cookie, body).await;
    assert_eq!(status_code(&answer), status, "{method} {path}: {answer}");
    let rows = ingress(door);
    assert_eq!(
        rows.len(),
        before + 1,
        "{method} {path} wrote one ingress row: {rows:?}"
    );
    let row = &rows[before];
    assert_eq!(row["route"], route, "{row}");
    assert_eq!(row["target"], "console", "O9 label until C5d: {row}");
    assert_eq!(row["status"], status, "{row}");
    assert_eq!(
        row["trace"].as_str().map(str::len),
        Some(32),
        "a 32-hex trace: {row}"
    );
    assert!(
        row.get("decision").is_none() && row.get("event").is_none(),
        "an ingress row is never a decision: {row}"
    );
    (answer, rows.len())
}

#[tokio::test]
async fn the_enrollment_bootstrap_and_the_operator_control_flow_cross_the_mount() {
    let door = test_support::control_door().await;
    let admin = door.cookie(Role::Admin);

    // The opened hub store already lists the hub's own row.
    let (fleet, _) =
        call_expecting_ingress(&door, "GET", "/fleet", Some(&admin), "", "fleet.list", 200).await;
    let rows = body_json(&fleet);
    assert_eq!(rows.as_array().map(Vec::len), Some(1), "{rows}");
    assert_eq!(rows[0]["id"], door.hub_node_id, "{rows}");

    // The hub's own fleet row is refused removal with the closed `hub_node` code, no side effect.
    let (answer, _) = call_expecting_ingress(
        &door,
        "DELETE",
        &format!("/fleet/{}", door.hub_node_id),
        Some(&admin),
        "",
        "fleet.remove",
        403,
    )
    .await;
    assert_eq!(body_json(&answer)["error"], "hub_node", "{answer}");

    // An authenticated operator mints one pairing code...
    let (answer, _) = call_expecting_ingress(
        &door,
        "POST",
        "/enroll",
        Some(&admin),
        "",
        "enroll.create",
        200,
    )
    .await;
    let enroll = body_json(&answer);
    let code = enroll["code"].as_str().expect("a pairing code").to_owned();
    assert_eq!(enroll["outstanding_codes"], 1, "{enroll}");

    // ...and the new machine spends it on the pre-auth row, with no cookie at all.
    let device = SigningKey::from_bytes(&[0x55; 32]);
    let device_id = auth::hex(&device.verifying_key().to_bytes());
    let ts = u64::try_from(crate::http::now_ms()).unwrap_or(0);
    let message = format!("register\n{device_id}\n{code}\n{ts}");
    let signature = auth::hex(&device.sign(message.as_bytes()).to_bytes());
    let register = json!({
        "id": device_id,
        "public_key": device_id,
        "code": code,
        "ts_ms": ts,
        "signature": signature,
        "name": "laptop",
    })
    .to_string();
    let before = ingress(&door).len();
    let raw = door.request("POST", "/devices", None, None, &register);
    let answer = test_support::http(door.address, &raw).await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    let registered = body_json(&answer);
    assert_eq!(registered["id"], device_id, "{registered}");
    assert_eq!(registered["name"], "laptop", "{registered}");
    assert_eq!(
        registered["token"].as_str().map(str::len),
        Some(64),
        "the one-time channel token: {registered}"
    );
    assert!(
        registered["enrollment"].is_object() && registered["subkey"].is_object(),
        "the enrollment credential and its epoch subkey certificate are always emitted: {registered}"
    );
    let rows_now = ingress(&door);
    assert_eq!(rows_now.len(), before + 1, "{rows_now:?}");
    assert_eq!(rows_now[before]["route"], "devices.register");
    assert_eq!(rows_now[before]["target"], "console");
    assert_eq!(rows_now[before]["status"], 200);

    // The new machine is in the fleet beside the hub.
    let (fleet, _) =
        call_expecting_ingress(&door, "GET", "/fleet", Some(&admin), "", "fleet.list", 200).await;
    let rows = body_json(&fleet);
    let ids: Vec<&str> = rows
        .as_array()
        .expect("an array")
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    assert_eq!(ids.len(), 2, "{rows}");
    assert!(ids.contains(&door.hub_node_id.as_str()), "{rows}");
    assert!(ids.contains(&device_id.as_str()), "{rows}");

    // Token and grant wire shapes over the mounted router; the token is shown once.
    let token_body = json!({
        "name": "ops",
        "device_id": device_id,
        "tools": ["state.get"],
        "allow_destructive": false,
    })
    .to_string();
    let (answer, _) = call_expecting_ingress(
        &door,
        "POST",
        "/tokens",
        Some(&admin),
        &token_body,
        "tokens.create",
        201,
    )
    .await;
    let created = body_json(&answer);
    let token_id = created["id"].as_str().expect("the token id").to_owned();
    assert!(
        created["token"]
            .as_str()
            .is_some_and(|token| token.starts_with("srm_")),
        "{created}"
    );
    let (answer, _) = call_expecting_ingress(
        &door,
        "GET",
        "/tokens",
        Some(&admin),
        "",
        "tokens.list",
        200,
    )
    .await;
    let listed = body_json(&answer);
    assert_eq!(listed.as_array().map(Vec::len), Some(1), "{listed}");
    assert_eq!(listed[0]["id"], token_id, "{listed}");
    assert!(
        listed[0].get("token").is_none() && listed[0].get("hash").is_none(),
        "the list is metadata only: {listed}"
    );

    let grant_body = json!({
        "device_id": device_id,
        "tools": ["state.get"],
        "expires_in_s": 60,
    })
    .to_string();
    let (answer, _) = call_expecting_ingress(
        &door,
        "POST",
        "/grants",
        Some(&admin),
        &grant_body,
        "grants.create",
        200,
    )
    .await;
    let grant = body_json(&answer);
    assert!(grant["grant"].is_object(), "{grant}");
    assert!(grant["signature"].is_string(), "{grant}");
    assert!(
        grant["subkey"].is_object(),
        "the grant is subkey-signed: {grant}"
    );

    // Removing the second machine bumps and persists the workspace epoch; the hub row stays.
    let (answer, _) = call_expecting_ingress(
        &door,
        "DELETE",
        &format!("/fleet/{device_id}"),
        Some(&admin),
        "",
        "fleet.remove",
        204,
    )
    .await;
    assert!(
        test_support::body(&answer).is_empty(),
        "204 has no body: {answer:?}"
    );
    // The old epoch assertion now reaches the gate and is refused by the control role's own
    // epoch check (the entry's one verification does not keep a stale epoch alive), and it
    // still writes its one ingress row because the request was dispatched.
    let (answer, _) =
        call_expecting_ingress(&door, "GET", "/fleet", Some(&admin), "", "fleet.list", 403).await;
    assert_eq!(body_json(&answer)["error"], "stale_epoch", "{answer}");

    // A fresh assertion for the new epoch is admitted (root arm; the entry's workspace pin is
    // the boot epoch, and a raised claim is accepted by the entry then checked by the handlers).
    // The hub row stayed listed after the second machine was removed.
    let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
    let fresh = door.cookie_with(&door.root, Role::Admin, door.epoch + 1, now, now + 300_000);
    let (fleet, _) =
        call_expecting_ingress(&door, "GET", "/fleet", Some(&fresh), "", "fleet.list", 200).await;
    let rows = body_json(&fleet);
    assert_eq!(rows.as_array().map(Vec::len), Some(1), "{rows}");
    assert_eq!(rows[0]["id"], door.hub_node_id, "{rows}");

    // The control role's action rows land in the hub audit index (`<data>/audit.db`), not the
    // ingress log: `events.jsonl` carries ingress rows alone.
    let all = door.index_rows();
    for kind in ["enroll", "register", "token", "grant"] {
        assert!(
            all.iter().any(|row| row["kind"] == kind),
            "missing control action row {kind}: {all:?}"
        );
    }
    assert!(
        all.iter().all(|row| row["kind"] != "mcp"),
        "the mount writes no relay mcp row: {all:?}"
    );
}

#[tokio::test]
async fn pre_dispatch_refusals_write_no_ingress_row_and_member_writes_are_role_denied() {
    let door = test_support::control_door().await;
    let admin = door.cookie(Role::Admin);
    let member = door.cookie(Role::Member);

    // No assertion cookie: the gate refuses before any control handler; no ingress row.
    let answer = door.call("GET", "/fleet", None, "").await;
    assert_eq!(status_code(&answer), 401, "{answer}");
    assert_eq!(body_json(&answer)["error"], "entry_auth_required");
    assert!(ingress(&door).is_empty(), "{:?}", ingress(&door));

    // A cookie-bearing state-changing request from a foreign origin is the entry's existing
    // cross-origin refusal; it never reaches the handler and writes no row.
    let raw = door.request(
        "POST",
        "/enroll",
        Some(&admin),
        Some("https://evil.example"),
        "",
    );
    let answer = test_support::http(door.address, &raw).await;
    assert_eq!(status_code(&answer), 403, "{answer}");
    assert_eq!(body_json(&answer)["error"], "entry_cross_origin");
    assert!(ingress(&door).is_empty(), "{:?}", ingress(&door));

    // A form-shaped POST with neither Origin nor a same-origin fetch marker is refused too.
    let raw = door.request("POST", "/enroll", Some(&admin), None, "");
    let answer = test_support::http(door.address, &raw).await;
    assert_eq!(status_code(&answer), 403, "{answer}");
    assert_eq!(body_json(&answer)["error"], "entry_cross_origin");
    assert!(ingress(&door).is_empty(), "{:?}", ingress(&door));

    // A malformed body never reaches the handler (the proof binds a JSON body): no row, no code.
    let raw = door.request(
        "POST",
        "/enroll",
        Some(&admin),
        Some("https://localhost"),
        "not-json",
    );
    let answer = test_support::http(door.address, &raw).await;
    assert_eq!(status_code(&answer), 400, "{answer}");
    assert_eq!(body_json(&answer)["error"], "bad_request");
    assert!(ingress(&door).is_empty(), "{:?}", ingress(&door));

    // Expired, foreign-workspace and malformed assertions all fail the same closed gate.
    let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
    let expired = door.cookie_with(
        &door.root,
        Role::Admin,
        door.epoch,
        now - 1_200_000,
        now - 600_000,
    );
    let foreign = door.foreign_cookie(Role::Admin);
    for (label, cookie) in [
        ("expired", expired),
        ("foreign", foreign),
        ("malformed", "not-an-assertion".to_owned()),
    ] {
        let answer = door.call("GET", "/fleet", Some(&cookie), "").await;
        assert_eq!(status_code(&answer), 401, "{label}: {answer}");
        assert_eq!(
            body_json(&answer)["error"],
            "entry_auth_required",
            "{label}"
        );
        assert!(
            ingress(&door).is_empty(),
            "{label} wrote an ingress row: {:?}",
            ingress(&door)
        );
    }

    // A member is authenticated, so its write IS dispatched - role denial is the handler's
    // decision, with one ingress row and one audit `denied` row, never a gate refusal.
    let token_body = json!({
        "name": "ops",
        "device_id": "00".repeat(32),
        "tools": ["state.get"],
        "allow_destructive": false,
    })
    .to_string();
    let answer = door
        .call("POST", "/tokens", Some(&member), &token_body)
        .await;
    assert_eq!(status_code(&answer), 403, "{answer}");
    assert_eq!(body_json(&answer)["error"], "workspace_policy_denied");
    let rows = ingress(&door);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["route"], "tokens.create");
    assert_eq!(rows[0]["status"], 403);
    assert!(
        door.index_rows().iter().any(|row| row["kind"] == "denied"),
        "the handler audited its refusal: {:?}",
        door.index_rows()
    );

    // A same-origin fetch marker lets a state-changing call through without an Origin header.
    let member_token = door.cookie(Role::Member);
    let raw = format!(
        "POST /enroll HTTP/1.1\r\nHost: localhost\r\nCookie: summrise_entry={member_token}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let answer = test_support::http(door.address, &raw).await;
    assert_eq!(status_code(&answer), 200, "{answer}");
    assert_eq!(ingress(&door).len(), 2, "the allowed call wrote its row");
}

#[tokio::test]
async fn the_assertion_mint_returns_the_subkey_header_and_audits_one_auth_row() {
    let door = test_support::control_door().await;
    let admin = door.cookie(Role::Admin);
    let holder = SigningKey::from_bytes(&[0x66; 32]);
    let holder_hex = auth::hex(&holder.verifying_key().to_bytes());
    let body = json!({ "holder": holder_hex, "audience": "workspace" }).to_string();
    let (answer, _) = call_expecting_ingress(
        &door,
        "POST",
        "/principal/assertion",
        Some(&admin),
        &body,
        "assertion.mint",
        200,
    )
    .await;

    // The assertion is holder-bound, for the verified caller, at this epoch, and subkey-signed.
    let envelope = summrise_protocol::AssertionEnvelope::from_value(&body_json(&answer))
        .expect("the mint returns an assertion envelope");
    assert_eq!(envelope.assertion.holder, holder_hex);
    assert_eq!(envelope.assertion.workspace, door.workspace);
    assert_eq!(envelope.assertion.principal, "11".repeat(16));
    assert_eq!(envelope.assertion.role, Role::Admin);
    assert_eq!(envelope.assertion.grant_epoch, door.epoch);
    let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
    let certificate_json = test_support::header(&answer, "x-summrise-subkey")
        .unwrap_or_else(|| panic!("the subkey header is present: {answer}"));
    let certificate_value: Value =
        serde_json::from_str(certificate_json).expect("the header is certificate JSON");
    let certificate =
        summrise_protocol::SubkeyCertificate::from_value(&certificate_value).expect("a cert");
    let chained = certificate
        .verify_chain(
            &door.root.verifying_key(),
            door.epoch,
            envelope.assertion.grant_epoch,
            now,
        )
        .expect("the header certificate chains to the pinned root");
    assert_eq!(
        chained,
        door.subkey.verifying_key(),
        "the header names the role's epoch subkey"
    );
    assert_eq!(
        test_support::header(&answer, "access-control-expose-headers"),
        Some("x-summrise-subkey")
    );
    assert!(
        !test_support::body(&answer).contains("subkey"),
        "the certificate rides a header, never the body: {answer}"
    );

    // One `auth` action row (detail `assertion`) in the hub audit index beside the ingress row,
    // and no persisted holder key/assertion in either log.
    let rows = door.index_rows();
    let auth_rows: Vec<&Value> = rows.iter().filter(|row| row["kind"] == "auth").collect();
    assert_eq!(auth_rows.len(), 1, "{rows:?}");
    assert_eq!(auth_rows[0]["detail"], "assertion", "{}", auth_rows[0]);
    assert_eq!(auth_rows[0]["status"], 200, "{}", auth_rows[0]);
    let audit_text = std::fs::read_to_string(door.data.join("events.jsonl")).expect("the log");
    let index_text = serde_json::to_string(&rows).expect("the index rows serialize");
    for text in [&audit_text, &index_text] {
        assert!(
            !text.contains(&holder_hex),
            "the holder key is never audited"
        );
        assert!(
            !text.contains(&envelope.signature),
            "the assertion is never audited"
        );
    }

    // A subkey-signed assertion is admitted through the gate's chained-subkey arm.
    let subkey_cookie = door.subkey_cookie(Role::Admin, door.epoch);
    let (answer, _) = call_expecting_ingress(
        &door,
        "GET",
        "/fleet",
        Some(&subkey_cookie),
        "",
        "fleet.list",
        200,
    )
    .await;
    assert_eq!(body_json(&answer).as_array().map(Vec::len), Some(1));
}

/// The page assertion mint follows the verified browser session role at the entry boundary:
/// operator/admin sessions get destructive consent; a member session keeps it false.
#[tokio::test]
async fn the_assertion_mint_carries_destructive_consent_for_operator_and_admin_only() {
    let door = test_support::control_door().await;
    let holder = SigningKey::from_bytes(&[0x68; 32]);
    let holder_hex = auth::hex(&holder.verifying_key().to_bytes());
    let body = json!({ "holder": holder_hex, "audience": "workspace" }).to_string();

    for (label, role, allow_destructive) in [
        ("admin", Role::Admin, true),
        ("operator", Role::Operator, true),
        ("member", Role::Member, false),
    ] {
        let cookie = door.cookie(role);
        let (answer, _) = call_expecting_ingress(
            &door,
            "POST",
            "/principal/assertion",
            Some(&cookie),
            &body,
            "assertion.mint",
            200,
        )
        .await;
        let envelope = summrise_protocol::AssertionEnvelope::from_value(&body_json(&answer))
            .expect("the mint returns an assertion envelope");
        assert_eq!(envelope.assertion.role, role, "{label}");
        assert_eq!(
            envelope.assertion.allow_destructive, allow_destructive,
            "{label}: the mint derives destructive consent from the verified session role"
        );
    }
}
