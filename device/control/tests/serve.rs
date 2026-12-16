//! The serve layer (`summrise_control::serve`): route table vs router, the verified-principal
//! gate, role bounds, and the handlers moved from the console — fleet, enrollment, tokens,
//! grants, workspace/members, mesh, tools, assertion mint and browser route issuance.

mod common;

use std::collections::HashSet;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};
use summrise_control::preauth::PREAUTH_ROUTES;
use summrise_control::role::ControlFactKind;
use summrise_control::serve::state::VerifiedPrincipal;
use summrise_control::serve::{
    control_paths, route_by_id, ApiError, BrowserRouteRefusal, BrowserRouteRequest, ControlAuth,
    CONTROL_ROUTES,
};
use summrise_control::workspace::{Member, PrincipalId, Role};
use summrise_protocol::principal::Role as ClaimRole;
use summrise_protocol::{ServiceName, UriScheme};

fn route_path(row: &summrise_control::serve::ControlRoute, device: &str) -> String {
    row.path
        .replace(":id", device)
        .replace(":connection", "conn-1")
}

// ---------------------------------------------------------------------------
// Route table / router alignment / gate
// ---------------------------------------------------------------------------

#[test]
fn route_table_is_32_rows_over_28_paths_and_preauth_is_one_row() {
    assert_eq!(CONTROL_ROUTES.len(), 32);
    assert_eq!(control_paths().len(), 28);
    let ids: HashSet<&str> = CONTROL_ROUTES.iter().map(|r| r.id).collect();
    assert_eq!(ids.len(), 32, "route ids must be unique");
    let rows: HashSet<(&str, &str)> = CONTROL_ROUTES.iter().map(|r| (r.method, r.path)).collect();
    assert_eq!(rows.len(), 32, "method+path rows must be unique");
    // Classes: member reads/enroll/rename/remove/assertion, operator grants, admin writes.
    assert_eq!(
        route_by_id("grants.create").unwrap().auth,
        ControlAuth::Operator
    );
    assert_eq!(
        route_by_id("tokens.create").unwrap().auth,
        ControlAuth::Admin
    );
    assert_eq!(
        route_by_id("assertion.mint").unwrap().auth,
        ControlAuth::Member
    );
    assert_eq!(
        route_by_id("fleet.remove").unwrap().auth,
        ControlAuth::Member
    );
    // Task-required absences: no /peer/resolve and no /fleet/:id/tools in the hub table.
    assert!(route_by_id("peer.resolve").is_none());
    assert!(CONTROL_ROUTES.iter().all(|r| r.path != "/peer/resolve"));
    assert!(CONTROL_ROUTES.iter().all(|r| r.path != "/fleet/:id/tools"));
    assert!(route_by_id("devices.register").is_none());
    // Pre-auth: exactly one row, POST /devices.
    assert_eq!(PREAUTH_ROUTES.len(), 1);
    assert_eq!(PREAUTH_ROUTES[0].id, "devices.register");
    assert_eq!(PREAUTH_ROUTES[0].method, "POST");
    assert_eq!(PREAUTH_ROUTES[0].path, "/devices");
    assert_eq!(PREAUTH_ROUTES[0].auth, ControlAuth::Enroll);
    // The table's auth spelling is stable for the matrix.
    assert_eq!(route_by_id("tokens.list").unwrap().auth_name(), "member");
    assert_eq!(
        route_by_id("grants.create").unwrap().auth_name(),
        "operator"
    );
    assert_eq!(route_by_id("members.role").unwrap().auth_name(), "admin");
    assert!(route_by_id("fleet.connections.remove")
        .unwrap()
        .has_params());
    assert!(!route_by_id("fleet.list").unwrap().has_params());
}

#[tokio::test]
async fn every_control_row_refuses_a_missing_or_foreign_or_stale_principal_closed() {
    let fixture = Fixture::new("serve-gate", None).await;
    let router = summrise_control::serve::router(fixture.state.clone());
    let other_workspace = "ab".repeat(16);
    let foreign = VerifiedPrincipal {
        workspace: other_workspace.clone(),
        principal_id: fixture.member_id.clone(),
        role: ClaimRole::Admin,
        epoch: 1,
        expires_at_ms: NOW + 60_000,
    };
    let stale = VerifiedPrincipal {
        workspace: fixture.workspace_id.as_hex(),
        principal_id: fixture.member_id.clone(),
        role: ClaimRole::Admin,
        epoch: 0,
        expires_at_ms: NOW + 60_000,
    };
    let mut seen: HashSet<(&str, &str)> = HashSet::new();
    for row in CONTROL_ROUTES {
        let path = route_path(row, &fixture.device_a);
        let method = Method::from_bytes(row.method.as_bytes()).unwrap();
        let body = (row.method == "POST").then(|| json!({}));

        // No verified extension: 401 unauthorized, no route id or workspace leaks into the body.
        let answer = send(&router, method.clone(), &path, body.clone(), None, &[]).await;
        assert_eq!(
            answer.status,
            StatusCode::UNAUTHORIZED,
            "{} {} must refuse a missing principal",
            row.method,
            path
        );
        assert_eq!(answer.body, json!({ "error": "unauthorized" }), "{row:?}");
        assert!(!answer
            .body
            .to_string()
            .contains(&fixture.workspace_id.as_hex()));

        // Foreign workspace: closed 403 workspace_denied, no workspace id or device in the body.
        let answer = send(
            &router,
            method.clone(),
            &path,
            body.clone(),
            Some(foreign.clone()),
            &[],
        )
        .await;
        assert_eq!(
            answer.status,
            StatusCode::FORBIDDEN,
            "{} {}",
            row.method,
            path
        );
        assert_eq!(
            answer.body["error"], "workspace_denied",
            "{row:?}: {:?}",
            answer.body
        );
        assert!(!answer.body.to_string().contains(&other_workspace));
        assert!(!answer
            .body
            .to_string()
            .contains(&fixture.workspace_id.as_hex()));

        // Verified principal behind the workspace epoch: closed 403 stale_epoch.
        let answer = send(
            &router,
            method.clone(),
            &path,
            body,
            Some(stale.clone()),
            &[],
        )
        .await;
        assert_eq!(
            answer.status,
            StatusCode::FORBIDDEN,
            "{} {}",
            row.method,
            path
        );
        assert_eq!(
            answer.body["error"], "stale_epoch",
            "{row:?}: {:?}",
            answer.body
        );

        seen.insert((row.method, row.path));
    }
    assert_eq!(seen.len(), 32);
    assert!(
        fixture.rows().await.is_empty(),
        "an unauthenticated refusal is not audited"
    );
}

#[tokio::test]
async fn role_bounds_follow_the_route_table_and_refusals_are_audited() {
    let fixture = Fixture::new("serve-bounds", Some("http://127.0.0.1:8080")).await;
    fixture.seed_device(&fixture.device_a, None);
    let router = summrise_control::serve::router(fixture.state.clone());

    // A member reads the member rows the table marks as member.
    for (method, path) in [
        (Method::GET, "/fleet"),
        (Method::GET, "/tokens"),
        (Method::GET, "/workspace"),
        (Method::GET, "/workspace/mesh"),
        (Method::GET, "/members"),
        (Method::GET, "/tools"),
        (Method::GET, "/mesh"),
        (Method::GET, "/enroll/status"),
        (Method::GET, &format!("/fleet/{}/mesh", fixture.device_a)),
        (
            Method::GET,
            &format!("/fleet/{}/connections", fixture.device_a),
        ),
    ] {
        let answer = send(
            &router,
            method.clone(),
            path,
            None,
            Some(fixture.member()),
            &[],
        )
        .await;
        assert_eq!(
            answer.status,
            StatusCode::OK,
            "{method} {path}: {:?}",
            answer.body
        );
    }
    let answer = send(
        &router,
        Method::POST,
        "/enroll",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert!(answer.body["code"].as_str().is_some());

    // A member may rename/remove and mint its own assertion.
    let answer = send(
        &router,
        Method::POST,
        &format!("/fleet/{}/name", fixture.device_a),
        Some(json!({ "name": "renamed-by-member" })),
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["name"], "renamed-by-member");

    // Operator: may create a grant; an admin write is still refused; token mint refused.
    let answer = send(
        &router,
        Method::POST,
        "/grants",
        Some(json!({
            "device_id": fixture.device_a,
            "tools": ["files.read"],
            "expires_in_s": 300
        })),
        Some(fixture.operator()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    for (method, path, body) in [
        (
            Method::POST,
            "/tokens",
            Some(json!({
                "name": "nope",
                "device_id": fixture.device_a,
                "tools": ["files.read"]
            })),
        ),
        (
            Method::POST,
            "/workspace/policy",
            Some(json!({ "policy": "strict" })),
        ),
        (
            Method::POST,
            "/workspace/grants",
            Some(json!({ "device_id": fixture.device_a })),
        ),
        (
            Method::POST,
            "/workspace/services",
            Some(json!({ "device_id": fixture.device_a, "service": "files.read" })),
        ),
        (
            Method::POST,
            "/workspace/shares",
            Some(
                json!({ "peer": "ab".repeat(16), "device_id": fixture.device_a, "service": "files.read" }),
            ),
        ),
        (
            Method::POST,
            "/workspace/mesh",
            Some(json!({ "broker": "http://127.0.0.1:8080" })),
        ),
        (
            Method::POST,
            "/members/join-codes",
            Some(json!({ "role": "member" })),
        ),
        (
            Method::POST,
            &format!("/members/{}/role", fixture.member_id),
            Some(json!({ "role": "member" })),
        ),
        (
            Method::POST,
            &format!("/members/{}/remove", fixture.member_id),
            None,
        ),
        (
            Method::DELETE,
            &format!("/tokens/{}", "00".repeat(16)),
            None,
        ),
    ] {
        let answer = send(
            &router,
            method.clone(),
            path,
            body,
            Some(fixture.operator()),
            &[],
        )
        .await;
        assert_eq!(
            answer.status,
            StatusCode::FORBIDDEN,
            "operator {method} {path}: {:?}",
            answer.body
        );
        assert_eq!(answer.body["error"], "workspace_policy_denied");
    }
    // Operator at POST /grants is allowed; member at /grants gets operator_required.
    let answer = send(
        &router,
        Method::POST,
        "/grants",
        Some(
            json!({ "device_id": fixture.device_a, "tools": ["files.read"], "expires_in_s": 300 }),
        ),
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["error"], "operator_required");

    // Member at an admin write: workspace_policy_denied.
    let answer = send(
        &router,
        Method::POST,
        "/workspace/policy",
        Some(json!({ "policy": "strict" })),
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["error"], "workspace_policy_denied");

    // Admin may write: policy, token create, member writes.
    let answer = send(
        &router,
        Method::POST,
        "/workspace/policy",
        Some(json!({ "policy": "strict" })),
        Some(fixture.admin()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["policy"], "strict");

    let rows = fixture.rows().await;
    let denied: Vec<&Value> = rows.iter().filter(|r| r["kind"] == "denied").collect();
    assert!(denied
        .iter()
        .any(|r| r["detail"] == "operator_required" && r["status"] == 403));
    assert!(
        denied
            .iter()
            .filter(|r| r["detail"] == "workspace_policy_denied")
            .count()
            >= 8
    );
}

#[tokio::test]
async fn principal_assertion_mint_is_bound_to_the_verified_caller_and_audited_once() {
    let fixture = Fixture::new("serve-assertion", None).await;
    let router = summrise_control::serve::router(fixture.state.clone());
    let holder = hex::encode(&fixture.root.verifying_key().to_bytes());
    let request = json!({ "holder": holder, "audience": "workspace", "ttl_ms": 60_000 });

    // Admin mints an admin/owner assertion; the role label is "session" (the console spelling).
    let answer = send(
        &router,
        Method::POST,
        "/principal/assertion",
        Some(request.clone()),
        Some(fixture.admin()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let envelope: summrise_protocol::AssertionEnvelope =
        serde_json::from_value(answer.body.clone()).expect("assertion envelope");
    assert_eq!(envelope.assertion.role, summrise_protocol::Role::Admin);
    assert_eq!(envelope.assertion.principal, fixture.admin().principal_id);
    assert_eq!(envelope.assertion.holder, holder);
    // The certificate rides the x-summrise-subkey header (never the body), epoch 1, chains root.
    let certificate_json = answer
        .headers
        .get("x-summrise-subkey")
        .expect("subkey header")
        .to_str()
        .unwrap();
    let certificate = summrise_protocol::SubkeyCertificate::from_value(
        &serde_json::from_str::<Value>(certificate_json).unwrap(),
    )
    .expect("subkey certificate parses");
    assert_eq!(certificate.epoch, 1);
    certificate
        .verify_root_signature(&fixture.root_vk())
        .unwrap();
    assert_eq!(
        certificate.public_key().unwrap(),
        fixture.subkey.verifying_key()
    );
    assert!(answer.headers.contains_key("access-control-expose-headers"));
    assert!(answer.body.get("subkey").is_none());

    // A member mints a member assertion for its own principal id, never owner/admin.
    let answer = send(
        &router,
        Method::POST,
        "/principal/assertion",
        Some(request.clone()),
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let member_envelope: summrise_protocol::AssertionEnvelope =
        serde_json::from_value(answer.body.clone()).expect("member assertion envelope");
    assert_eq!(
        member_envelope.assertion.role,
        summrise_protocol::Role::Member
    );
    assert_eq!(member_envelope.assertion.principal, fixture.member_id);
    assert_ne!(
        member_envelope.assertion.principal,
        fixture.admin().principal_id
    );

    // A well-formed credential carrying this member's assertion: when the request asks for the
    // same holder, the mint succeeds (the credential binds the holder only).
    let bound_holder = "11".repeat(32);
    let bound = json!({ "holder": bound_holder, "audience": "workspace", "ttl_ms": 60_000 });
    let minted = send(
        &router,
        Method::POST,
        "/principal/assertion",
        Some(bound.clone()),
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(minted.status, StatusCode::OK, "{:?}", minted.body);
    let credential = json!({
        "assertion": minted.body,
        "proof": {
            "proof": {
                "v": 1,
                "assertion_hash": "aa".repeat(32),
                "nonce": "bb".repeat(16),
                "issued_at_ms": NOW,
                "target": format!("page:{}", fixture.workspace_id.as_hex()),
                "request_hash": "cc".repeat(32)
            },
            "signature": "dd".repeat(64)
        }
    });
    let credential_text = credential.to_string();
    let answer = send(
        &router,
        Method::POST,
        "/principal/assertion",
        Some(bound),
        Some(fixture.member()),
        &[("x-summrise-principal-credential", &credential_text)],
    )
    .await;
    assert_eq!(
        answer.status,
        StatusCode::OK,
        "matching holder binding: {:?}",
        answer.body
    );

    // Holder-binding: a credential naming another holder than the request is refused and audited.
    let answer = send(
        &router,
        Method::POST,
        "/principal/assertion",
        Some(json!({ "holder": "22".repeat(32), "audience": "workspace" })),
        Some(fixture.member()),
        &[("x-summrise-principal-credential", &credential_text)],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["error"], "holder_mismatch");

    // Two authority headers: multiple_authorities; junk: malformed.
    let answer = send(
        &router,
        Method::POST,
        "/principal/assertion",
        Some(request.clone()),
        Some(fixture.member()),
        &[
            ("x-summrise-principal-credential", &credential_text),
            ("x-summrise-principal-credential", &credential_text),
        ],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["error"], "multiple_authorities");
    let answer = send(
        &router,
        Method::POST,
        "/principal/assertion",
        Some(request.clone()),
        Some(fixture.member()),
        &[("x-summrise-principal-credential", "not json")],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["error"], "malformed");

    // One auth row per successful mint (4), actor = the verified role; no holder/assertion/secret.
    let rows = fixture.rows().await;
    let auth: Vec<&Value> = rows.iter().filter(|r| r["kind"] == "auth").collect();
    assert_eq!(auth.len(), 4, "{auth:?}");
    let actors: Vec<&str> = auth.iter().map(|r| r["actor"].as_str().unwrap()).collect();
    assert!(actors.contains(&"admin"), "{actors:?}");
    assert!(actors.contains(&"member"), "{actors:?}");
    for row in &auth {
        assert_eq!(row["detail"], "assertion");
        assert_eq!(row["status"], 200);
        let text = row.to_string();
        assert!(!text.contains(&holder));
        assert!(!text.contains(&bound_holder));
        assert!(!text.contains(&fixture.member_id));
    }

    // An invalid request (unknown audience) is refused with a denied row.
    let answer = send(
        &router,
        Method::POST,
        "/principal/assertion",
        Some(json!({ "holder": holder, "audience": "nonsense" })),
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{:?}", answer.body);
    let rows = fixture.rows().await;
    assert!(rows
        .iter()
        .any(|r| r["kind"] == "denied" && r["status"] == 400));
}

#[tokio::test]
async fn principal_assertion_mint_derives_destructive_consent_from_the_verified_role() {
    let fixture = Fixture::new("serve-assertion-consent", None).await;
    let router = summrise_control::serve::router(fixture.state.clone());
    let holder = hex::encode(&fixture.root.verifying_key().to_bytes());
    let request = json!({ "holder": holder, "audience": "workspace", "ttl_ms": 60_000 });

    for (label, caller, role, allow_destructive) in [
        ("admin", fixture.admin(), ClaimRole::Admin, true),
        ("operator", fixture.operator(), ClaimRole::Operator, true),
        ("member", fixture.member(), ClaimRole::Member, false),
    ] {
        let answer = send(
            &router,
            Method::POST,
            "/principal/assertion",
            Some(request.clone()),
            Some(caller),
            &[],
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{label}: {:?}", answer.body);
        let envelope: summrise_protocol::AssertionEnvelope =
            serde_json::from_value(answer.body.clone()).expect("assertion envelope");
        assert_eq!(envelope.assertion.role, role, "{label}");
        assert_eq!(
            envelope.assertion.allow_destructive, allow_destructive,
            "{label}: destructive consent follows the verified browser session role"
        );
    }

    // The request cannot ask for destructive consent: the mint body has no such field.
    let answer = send(
        &router,
        Method::POST,
        "/principal/assertion",
        Some(json!({
            "holder": holder,
            "audience": "workspace",
            "allow_destructive": true,
        })),
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(
        answer.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a request-supplied destructive flag is refused: {:?}",
        answer.body
    );
}

// ---------------------------------------------------------------------------
// Fleet
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fleet_list_reports_presence_day_facts_and_omits_channel_only_members() {
    let fixture = Fixture::new("serve-fleet", None).await;
    fixture.seed_device(&fixture.device_a, Some("alpha"));
    fixture.presence.set(
        &fixture.device_a,
        summrise_control::serve::PresenceFacts {
            online: true,
            services: vec!["files.read".into()],
            version: Some("0.9.9".into()),
            host: Some(json!({"hostname": "alpha-box"})),
            update: Some(json!({"state": "current"})),
            last_frame_ms: Some(NOW - 1_000),
            last_left_ms: Some(NOW - 5_000),
            last_attempt: Some(summrise_control::serve::RetryFacts {
                attempts: 2,
                reason: "timeout".into(),
            }),
            advertised_tools: vec![],
        },
    );
    fixture.day.set(
        &fixture.device_a,
        summrise_control::serve::DayView {
            client_calls: 7,
            failed: 2,
            since_ms: Some(NOW - 3_600_000),
            bounded: true,
            scan_limit: Some(1000),
        },
    );
    let router = summrise_control::serve::router(fixture.state.clone());
    let answer = send(
        &router,
        Method::GET,
        "/fleet",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let rows = answer.body.as_array().expect("fleet is an array");
    // The hub itself is a registered device row; alpha is the second row.
    assert!(rows.len() >= 2, "{rows:?}");
    let alpha = rows
        .iter()
        .find(|row| row["id"] == fixture.device_a)
        .unwrap_or_else(|| panic!("alpha row missing: {rows:?}"));
    assert_eq!(alpha["name"], "alpha");
    assert_eq!(alpha["online"], true);
    assert_eq!(alpha["services"], json!(["files.read"]));
    assert_eq!(alpha["version"], "0.9.9");
    assert_eq!(alpha["host"], json!({"hostname": "alpha-box"}));
    assert_eq!(alpha["update"], json!({"state": "current"}));
    assert_eq!(alpha["last_frame_ms"], NOW - 1_000);
    assert_eq!(alpha["last_left_ms"], NOW - 5_000);
    assert_eq!(
        alpha["last_attempt"],
        json!({"attempts": 2, "reason": "timeout"})
    );
    assert_eq!(alpha["today"]["client_calls"], 7);
    assert_eq!(alpha["today"]["failed"], 2);
    // Channel/audit-only members are absent, not null.
    for omitted in ["last_outage", "channel_activity", "control_epoch"] {
        assert!(alpha.get(omitted).is_none(), "{omitted} leaked: {alpha:?}");
    }
    // A device with no source reports offline and omits absent facts.
    let hub = rows.iter().find(|row| row["id"] == fixture.hub_id).unwrap();
    assert_eq!(hub["online"], false);
    assert!(hub.get("today").is_none());
    assert!(hub.get("version").is_none());
}

#[tokio::test]
async fn fleet_rename_connections_and_remove_device_with_audit_facts_and_epoch_bump() {
    let fixture = Fixture::new("serve-remove", None).await;
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_b, None);
    let router = summrise_control::serve::router(fixture.state.clone());
    let admin = fixture.admin();

    // Rename: trims, rejects control chars and long names, clears on null, no audit row.
    let answer = send(
        &router,
        Method::POST,
        &format!("/fleet/{}/name", fixture.device_a),
        Some(json!({"name": "  box-one  "})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["name"], "box-one");
    let answer = send(
        &router,
        Method::POST,
        &format!("/fleet/{}/name", fixture.device_a),
        Some(json!({"name": "bad\nname"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["error"], "invalid_name");
    let long = "x".repeat(65);
    let answer = send(
        &router,
        Method::POST,
        &format!("/fleet/{}/name", fixture.device_a),
        Some(json!({"name": long})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    let answer = send(
        &router,
        Method::POST,
        &format!("/fleet/{}/name", fixture.device_a),
        Some(json!({"name": null})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert!(answer.body.get("name").is_none());
    let answer = send(
        &router,
        Method::POST,
        &format!("/fleet/{}/name", "ff".repeat(32)),
        Some(json!({"name": "x"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.body["error"], "no_such_device");
    assert!(fixture.events().contains(&"fleet"));
    assert!(
        fixture.rows().await.is_empty(),
        "a rename is not an audit action"
    );

    // Connections: list empty, save (201), list has it, remove (204), unknown (404).
    let answer = send(
        &router,
        Method::GET,
        &format!("/fleet/{}/connections", fixture.device_a),
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body, json!([]));
    let answer = send(
        &router,
        Method::POST,
        &format!("/fleet/{}/connections", fixture.device_a),
        Some(json!({"name": "prod", "kind": "ssh", "host": "10.0.0.5", "port": 22, "user": "ops"})),
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{:?}", answer.body);
    let connection_id = answer.body["id"]
        .as_str()
        .expect("connection id")
        .to_owned();
    assert_eq!(answer.body["name"], "prod");
    let answer = send(
        &router,
        Method::GET,
        &format!("/fleet/{}/connections", fixture.device_a),
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.body.as_array().unwrap().len(), 1);
    let answer = send(
        &router,
        Method::DELETE,
        &format!("/fleet/{}/connections/{}", fixture.device_a, connection_id),
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let answer = send(
        &router,
        Method::DELETE,
        &format!("/fleet/{}/connections/{}", fixture.device_a, connection_id),
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.body["error"], "no_such_connection");

    // Remove device A: its token is revoked with a `token_revoke` row before the epoch row;
    // the epoch moves to 2, the signed revocation snapshot names the peer, the fact sink sees
    // Epoch + Revocations, and the audit records both.
    let (meta, secret) = device_token(&fixture, &fixture.device_a, &["files.read"], Some(1));
    // The N+1 subkey certificate is available: the removal loads it after the pre-bump facts
    // and can then publish the epoch-2 control fact.
    fixture.install_epoch_certificate(2);
    let answer = send(
        &router,
        Method::DELETE,
        &format!("/fleet/{}", fixture.device_a),
        None,
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{:?}", answer.body);
    assert!(answer.body.is_null());
    assert_eq!(fixture.role.grant_epoch(), 2);
    assert!(fixture
        .role
        .devices
        .lock()
        .unwrap()
        .get_for(&fixture.device_a, &fixture.workspace_id)
        .is_none());
    // A revoked token authenticates as Unknown (its record is gone).
    assert_eq!(
        summrise_control::token::authenticate_token(&fixture.state, &secret, NOW),
        Err(summrise_control::token::TokenAuthRefusal::Unknown),
        "token {meta:?} must be revoked"
    );
    let snapshot = fixture
        .role
        .revocation_snapshot()
        .expect("revocation snapshot");
    assert!(
        snapshot.peers.iter().any(|peer| peer == &fixture.device_a),
        "{snapshot:?}"
    );
    let kinds = fixture.facts.kinds();
    assert!(kinds.contains(&ControlFactKind::Epoch), "{kinds:?}");
    assert!(kinds.contains(&ControlFactKind::Revocations), "{kinds:?}");
    let rows = fixture.rows().await;
    let revoke_rows: Vec<&Value> = rows
        .iter()
        .filter(|r| r["kind"] == "token_revoke")
        .collect();
    assert_eq!(revoke_rows.len(), 1, "{revoke_rows:?}");
    assert_eq!(revoke_rows[0]["status"], 204);
    assert_eq!(revoke_rows[0]["detail"], "device_removed");
    assert_eq!(revoke_rows[0]["device_id"], fixture.device_a);
    let _ = &meta.id;
    let epoch_row = rows
        .iter()
        .find(|r| r["kind"] == "workspace.epoch")
        .expect("epoch audit row");
    assert_eq!(epoch_row["status"], 200);
    assert_eq!(epoch_row["detail"], "grant_epoch 1 -> 2");
    // The epoch row is newer than the revocation row (console order).
    let revoke_pos = rows
        .iter()
        .position(|r| r["kind"] == "token_revoke")
        .unwrap();
    let epoch_pos = rows
        .iter()
        .position(|r| r["kind"] == "workspace.epoch")
        .unwrap();
    assert!(
        epoch_pos < revoke_pos,
        "newest-first: epoch row must precede the token_revoke row"
    );

    // The removal moved the epoch to 2: the old admin principal is stale; a current one asks.
    let admin_epoch2 = VerifiedPrincipal {
        workspace: fixture.workspace_id.as_hex(),
        principal_id: fixture.admin().principal_id,
        role: ClaimRole::Admin,
        epoch: 2,
        expires_at_ms: NOW + 60_000,
    };
    // Removing an unknown device is 404. The hub's own row is refused closed (`hub_node`)
    // before any side effect, so the epoch stays where the earlier removal left it.
    let answer = send(
        &router,
        Method::DELETE,
        &format!("/fleet/{}", "ff".repeat(32)),
        None,
        Some(admin_epoch2.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "no_such_device");
    let audit_rows_before = fixture.rows().await.len();
    let answer = send(
        &router,
        Method::DELETE,
        &format!("/fleet/{}", fixture.hub_id),
        None,
        Some(admin_epoch2),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "hub_node");
    assert_eq!(
        fixture.role.grant_epoch(),
        2,
        "the refused self-removal must not bump the epoch"
    );
    assert!(fixture
        .role
        .devices
        .lock()
        .unwrap()
        .get_for(&fixture.hub_id, &fixture.workspace_id)
        .is_some());
    assert_eq!(
        fixture.rows().await.len(),
        audit_rows_before,
        "the guard writes no audit row"
    );
}

#[tokio::test]
async fn hub_node_cannot_be_removed_and_the_refusal_has_no_side_effects() {
    let fixture = Fixture::new("serve-hub-guard", None).await;
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_b, None);
    let router = summrise_control::serve::router(fixture.state.clone());
    let admin = fixture.admin();

    // The hub's own row is visible in the fleet.
    let answer = send(
        &router,
        Method::GET,
        "/fleet",
        None,
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let rows = answer.body.as_array().expect("fleet array");
    assert!(
        rows.iter().any(|row| row["id"] == fixture.hub_id.as_str()),
        "the hub row must stay visible: {rows:?}"
    );

    // Tokens exist for the hub row and for another device.
    let (hub_token, hub_secret) = device_token(&fixture, &fixture.hub_id, &["files.read"], Some(1));
    let (a_token, a_secret) = device_token(&fixture, &fixture.device_a, &["files.read"], Some(1));
    assert!(fixture.rows().await.is_empty());
    assert_eq!(fixture.role.grant_epoch(), 1);
    assert!(fixture.role.revocation_snapshot().is_none());
    assert!(fixture.facts.facts().is_empty());

    // DELETE the hub id: closed 403 hub_node with the fixed sentence, before any side effect.
    let answer = send(
        &router,
        Method::DELETE,
        &format!("/fleet/{}", fixture.hub_id),
        None,
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "hub_node");
    assert_eq!(
        answer.body["message"],
        "the hub node cannot be removed from its own fleet"
    );
    // No token revoked, no epoch bump, no revocation appended, no audit row, no fact published;
    // the hub row is still registered and both tokens still authenticate at epoch 1.
    assert!(fixture
        .role
        .devices
        .lock()
        .unwrap()
        .get_for(&fixture.hub_id, &fixture.workspace_id)
        .is_some());
    assert_eq!(fixture.role.grant_epoch(), 1);
    assert!(fixture.role.revocation_snapshot().is_none());
    let listed = fixture
        .role
        .tokens
        .lock()
        .unwrap()
        .list_for(&fixture.workspace_id);
    assert!(listed.iter().any(|t| t.id == hub_token.id), "{listed:?}");
    assert!(listed.iter().any(|t| t.id == a_token.id), "{listed:?}");
    assert_eq!(listed.len(), 2);
    assert!(
        fixture.rows().await.is_empty(),
        "the guard writes no audit row"
    );
    assert!(
        fixture.facts.facts().is_empty(),
        "the guard publishes no fact"
    );
    assert!(summrise_control::token::authenticate_token(&fixture.state, &hub_secret, NOW).is_ok());
    assert!(summrise_control::token::authenticate_token(&fixture.state, &a_secret, NOW).is_ok());

    // Another device is still removable: the epoch moves, its token is revoked with a
    // `token_revoke` row, and the hub row survives.
    let answer = send(
        &router,
        Method::DELETE,
        &format!("/fleet/{}", fixture.device_a),
        None,
        Some(admin),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{:?}", answer.body);
    assert_eq!(fixture.role.grant_epoch(), 2);
    let snapshot = fixture
        .role
        .revocation_snapshot()
        .expect("revocation snapshot");
    assert!(snapshot.peers.iter().any(|peer| peer == &fixture.device_a));
    let rows = fixture.rows().await;
    assert!(rows
        .iter()
        .any(|r| r["kind"] == "token_revoke" && r["device_id"] == fixture.device_a.as_str()));
    assert!(rows.iter().any(|r| r["kind"] == "workspace.epoch"));
    assert!(fixture
        .role
        .devices
        .lock()
        .unwrap()
        .get_for(&fixture.hub_id, &fixture.workspace_id)
        .is_some());
    // The hub's token record survived the other device's removal (it is now simply stale at
    // the new epoch, not revoked); A's token record is gone.
    assert!(fixture
        .role
        .tokens
        .lock()
        .unwrap()
        .list_for(&fixture.workspace_id)
        .iter()
        .any(|t| t.id == hub_token.id));
    assert_eq!(
        summrise_control::token::authenticate_token(&fixture.state, &hub_secret, NOW),
        Err(summrise_control::token::TokenAuthRefusal::StaleEpoch)
    );
    assert_eq!(
        summrise_control::token::authenticate_token(&fixture.state, &a_secret, NOW),
        Err(summrise_control::token::TokenAuthRefusal::Unknown)
    );
}

// ---------------------------------------------------------------------------
// Enrollment
// ---------------------------------------------------------------------------

#[tokio::test]
async fn enroll_mints_spends_and_reports_and_too_many_codes_is_a_429_with_retry() {
    let fixture = Fixture::new("serve-enroll", None).await;
    let router = summrise_control::serve::router(fixture.state.clone());
    let answer = send(
        &router,
        Method::POST,
        "/enroll",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let code = answer.body["code"].as_str().expect("code").to_owned();
    assert_eq!(code.len(), 64, "enrollment code shape: {code}");
    assert!(code
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    assert_eq!(answer.body["expires_at_ms"], NOW + 15 * 60 * 1000);
    assert_eq!(answer.body["outstanding_codes"], 1);
    let audit_rows = fixture.rows().await;
    assert!(audit_rows
        .iter()
        .any(|r| r["kind"] == "enroll" && r["status"] == 200));

    let answer = send(
        &router,
        Method::GET,
        "/enroll/status",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body["outstanding_codes"], 1);

    // Fill the outstanding cap (16) through the store; the route answers 429 `too_many_codes`
    // with Retry-After/retry_after_ms and the capacity counts.
    let cap = 16usize;
    {
        let mut codes = fixture.role.codes.lock().unwrap();
        while codes.status(NOW).outstanding_codes < cap {
            codes
                .issue_for(NOW, &fixture.workspace_id)
                .expect("code issues under the cap");
        }
    }
    let answer = send(
        &router,
        Method::POST,
        "/enroll",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(
        answer.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{:?}",
        answer.body
    );
    assert_eq!(answer.body["error"], "too_many_codes");
    assert_eq!(answer.body["outstanding_codes"], cap);
    let retry = answer.body["retry_after_ms"]
        .as_u64()
        .expect("retry_after_ms");
    assert!(retry > 0 && retry <= 15 * 60 * 1000, "{retry}");
    assert!(answer.headers.get("retry-after").is_some());
    let rows = fixture.rows().await;
    assert!(rows
        .iter()
        .any(|r| r["kind"] == "denied" && r["detail"] == "too_many_codes" && r["status"] == 429));
}

// ---------------------------------------------------------------------------
// Grants and tokens
// ---------------------------------------------------------------------------

#[tokio::test]
async fn grants_create_is_operator_only_subkey_signed_and_audited_with_consent() {
    let fixture = Fixture::new("serve-grants", None).await;
    fixture.seed_device(&fixture.device_a, None);
    let router = summrise_control::serve::router(fixture.state.clone());
    let answer = send(
        &router,
        Method::POST,
        "/grants",
        Some(json!({
            "device_id": fixture.device_a,
            "tools": ["files.read", "files.write"],
            "expires_in_s": 300,
            "allow_destructive": true
        })),
        Some(fixture.operator()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let envelope: summrise_control::grants::GrantEnvelope =
        serde_json::from_value(answer.body.clone()).expect("grant envelope");
    assert_eq!(envelope.grant.device_id, fixture.device_a);
    assert_eq!(envelope.grant.tools, vec!["files.read", "files.write"]);
    assert!(envelope.grant.allow_destructive);
    assert_eq!(envelope.grant.grant_epoch, 1);
    assert_eq!(envelope.grant.expires_at_ms, NOW + 300_000);
    // Verify under the epoch subkey and chain the sibling certificate.
    let certificate = summrise_protocol::SubkeyCertificate::from_value(
        answer.body.get("subkey").expect("subkey sibling"),
    )
    .expect("sibling certificate parses");
    assert_eq!(certificate.epoch, 1);
    certificate
        .verify_root_signature(&fixture.root_vk())
        .unwrap();
    let message = summrise_control::grants::canonical_message(&envelope.grant);
    let signature = ed25519_dalek::Signature::from_bytes(
        &hex::decode_64(&envelope.signature).expect("signature hex"),
    );
    certificate
        .public_key()
        .unwrap()
        .verify_strict(message.as_bytes(), &signature)
        .expect("grant verifies under the certificate");
    // Audit: one grant row naming the device and consent, no signature/key material.
    let rows = fixture.rows().await;
    let grant_row = rows
        .iter()
        .find(|r| r["kind"] == "grant")
        .expect("grant row");
    assert_eq!(grant_row["status"], 200);
    assert_eq!(grant_row["device_id"], fixture.device_a);
    assert_eq!(grant_row["detail"], "allow_destructive=true");
    assert!(!grant_row.to_string().contains(&envelope.signature));

    // Refusals are audited: unknown device 404, invalid tool 400, member 403 operator_required.
    for (body, status, code) in [
        (
            json!({"device_id": "ff".repeat(32), "tools": ["files.read"], "expires_in_s": 3600}),
            StatusCode::NOT_FOUND,
            "unknown_device",
        ),
        (
            json!({"device_id": fixture.device_a, "tools": ["no.such.tool"], "expires_in_s": 3600}),
            StatusCode::BAD_REQUEST,
            "unknown_tool",
        ),
        (
            json!({"device_id": fixture.device_a, "tools": [], "expires_in_s": 3600}),
            StatusCode::BAD_REQUEST,
            "empty_tools",
        ),
        (
            json!({"device_id": fixture.device_a, "tools": ["files.read"], "expires_in_s": 1}),
            StatusCode::BAD_REQUEST,
            "expiry_too_short",
        ),
        (
            json!({"device_id": fixture.device_a, "tools": ["files.read"], "expires_in_s": 604_801}),
            StatusCode::BAD_REQUEST,
            "expiry_too_long",
        ),
        (
            json!({"device_id": fixture.device_a, "tools": ["files.read"], "expires_in_s": 3600}),
            StatusCode::BAD_REQUEST,
            "epoch_lifetime_too_long",
        ),
    ] {
        let answer = send(
            &router,
            Method::POST,
            "/grants",
            Some(body),
            Some(fixture.admin()),
            &[],
        )
        .await;
        assert_eq!(answer.status, status, "{:?}", answer.body);
        assert_eq!(answer.body["error"], code);
    }
    let answer = send(
        &router,
        Method::POST,
        "/grants",
        Some(json!({"device_id": fixture.device_a, "tools": ["files.read"], "expires_in_s": 3600})),
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["error"], "operator_required");
}

#[tokio::test]
async fn tokens_create_list_rotate_revoke_with_audit_facts_and_plugin_tool_checks() {
    let fixture = Fixture::new("serve-tokens", None).await;
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_b, None);
    let router = summrise_control::serve::router(fixture.state.clone());
    let admin = fixture.admin();

    // Scope shape refusals.
    for (body, code) in [
        (
            json!({"name": "both", "device_id": fixture.device_a, "device_ids": [fixture.device_a], "tools": ["files.read"]}),
            "ambiguous_scope",
        ),
        (
            json!({"name": "neither", "tools": ["files.read"]}),
            "device_required",
        ),
    ] {
        let answer = send(
            &router,
            Method::POST,
            "/tokens",
            Some(body),
            Some(admin.clone()),
            &[],
        )
        .await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{:?}", answer.body);
        assert_eq!(answer.body["error"], code);
    }

    // Create a fleet token: 201 with the one-time secret; the audit row names the device(s) and
    // never the secret; the list carries metadata only (no hash, no plaintext, no owner).
    let created = send(
        &router,
        Method::POST,
        "/tokens",
        Some(json!({
            "name": "fleet-token",
            "device_ids": [fixture.device_a, fixture.device_b],
            "tools": ["files.read"],
            "expires_in_s": 3600
        })),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let token_id = created.body["id"].as_str().expect("token id").to_owned();
    let secret = created.body["token"]
        .as_str()
        .expect("token secret")
        .to_owned();
    assert!(secret.starts_with("srm_"));
    assert_eq!(created.body["kind"], "fleet");
    assert_eq!(
        created.body["role"], "admin",
        "the claim is the minter's verified role"
    );
    assert_eq!(created.body["expires_at_ms"], NOW + 3_600_000);
    let audit_rows = fixture.rows().await;
    let token_rows: Vec<&Value> = audit_rows.iter().filter(|r| r["kind"] == "token").collect();
    assert_eq!(token_rows.len(), 1, "{token_rows:?}");
    assert_eq!(token_rows[0]["status"], 201);
    assert_eq!(token_rows[0]["detail"], "allow_destructive=false");
    assert!(
        token_rows[0]["device_id"].is_null(),
        "an aggregate token names no device"
    );
    assert!(!token_rows[0].to_string().contains(&secret));
    assert!(fixture.events().contains(&"token"));

    let listed = send(
        &router,
        Method::GET,
        "/tokens",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK);
    let rows = listed.body.as_array().unwrap();
    let row = rows
        .iter()
        .find(|r| r["id"] == token_id.as_str())
        .expect("listed token");
    assert_eq!(row["name"], "fleet-token");
    assert_eq!(
        row["device_ids"],
        json!([fixture.device_a, fixture.device_b])
    );
    assert!(row.get("hash").is_none(), "hash leaked: {row:?}");
    assert!(row.get("token").is_none(), "secret leaked: {row:?}");
    assert!(row.get("owner").is_none(), "owner leaked: {row:?}");
    assert!(!listed.body.to_string().contains(&secret));

    // The created bearer authenticates and opens /mcp/all.
    let facts = summrise_control::token::authenticate_token(&fixture.state, &secret, NOW)
        .expect("created token authenticates");
    assert_eq!(facts.id, token_id);

    // Rotate: 201 with a new secret; the old secret dies; audit rows token(201)+token_revoke(201,
    // detail rotated); the token_changed fact published.
    fixture.audit.events(); // no-op read to keep the assertion below explicit
    let rotated = send(
        &router,
        Method::POST,
        &format!("/tokens/{token_id}/rotate"),
        Some(json!({})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(rotated.status, StatusCode::CREATED, "{:?}", rotated.body);
    let new_secret = rotated.body["token"]
        .as_str()
        .expect("rotated secret")
        .to_owned();
    assert_ne!(new_secret, secret);
    // Rotation issues a fresh record (new id) with the same scope and name; the old id is gone.
    let rotated_id = rotated.body["id"].as_str().expect("rotated id").to_owned();
    assert_ne!(rotated_id, token_id);
    assert_eq!(rotated.body["name"], "fleet-token");
    assert_eq!(rotated.body["kind"], "fleet");
    assert_eq!(
        summrise_control::token::authenticate_token(&fixture.state, &secret, NOW),
        Err(summrise_control::token::TokenAuthRefusal::Unknown),
        "the old secret must be dead after rotation"
    );
    assert!(summrise_control::token::authenticate_token(&fixture.state, &new_secret, NOW).is_ok());
    let audit_rows = fixture.rows().await;
    assert_eq!(
        audit_rows
            .iter()
            .filter(|r| r["kind"] == "token" && r["status"] == 201)
            .count(),
        2
    );
    let rotated_revoke: Vec<&Value> = audit_rows
        .iter()
        .filter(|r| r["kind"] == "token_revoke" && r["status"] == 201 && r["detail"] == "rotated")
        .collect();
    assert_eq!(rotated_revoke.len(), 1, "{rotated_revoke:?}");

    // Revoke: 204 with no body; the new secret dies; audit token_revoke 204; unknown id 404.
    let revoked = send(
        &router,
        Method::DELETE,
        &format!("/tokens/{rotated_id}"),
        None,
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT);
    assert!(revoked.body.is_null());
    assert_eq!(
        summrise_control::token::authenticate_token(&fixture.state, &new_secret, NOW),
        Err(summrise_control::token::TokenAuthRefusal::Unknown)
    );
    let audit_rows = fixture.rows().await;
    assert_eq!(
        audit_rows
            .iter()
            .filter(|r| r["kind"] == "token_revoke" && r["status"] == 204 && r["detail"].is_null())
            .count(),
        1
    );
    let answer = send(
        &router,
        Method::DELETE,
        &format!("/tokens/{}", "00".repeat(16)),
        None,
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.body["error"], "no_such_token");
    assert!(
        fixture
            .audit
            .events()
            .iter()
            .filter(|e| **e == "token")
            .count()
            >= 3
    );

    // Plugin tool checks: aggregate scope refuses any plugin tool; a device scope requires the
    // device online and advertising it.
    let plugin = "plugins.my_plugin";
    let answer = send(
        &router,
        Method::POST,
        "/tokens",
        Some(json!({"name": "agg-plugin", "device_ids": [fixture.device_a], "tools": [plugin]})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["error"], "unknown_tool");
    // Offline device: refused with the connect sentence.
    let answer = send(
        &router,
        Method::POST,
        "/tokens",
        Some(json!({"name": "dev-plugin", "device_id": fixture.device_a, "tools": [plugin]})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["error"], "unknown_tool");
    assert!(
        answer.body["message"]
            .as_str()
            .unwrap()
            .contains("not connected"),
        "{:?}",
        answer.body
    );
    // Online but not advertising: refused naming the tool.
    fixture.presence.online(&fixture.device_a);
    let answer = send(
        &router,
        Method::POST,
        "/tokens",
        Some(json!({"name": "dev-plugin", "device_id": fixture.device_a, "tools": [plugin]})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert!(
        answer.body["message"].as_str().unwrap().contains(plugin),
        "{:?}",
        answer.body
    );
    // Online and advertising: created, with the plugin tool recorded.
    fixture.presence.set(
        &fixture.device_a,
        summrise_control::serve::PresenceFacts {
            online: true,
            advertised_tools: vec![plugin.into()],
            ..Default::default()
        },
    );
    let answer = send(
        &router,
        Method::POST,
        "/tokens",
        Some(json!({"name": "dev-plugin", "device_id": fixture.device_a, "tools": [plugin]})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{:?}", answer.body);
    assert_eq!(answer.body["kind"], "device");
    assert_eq!(answer.body["tools"], json!([plugin]));

    // Unknown device in scope: 404.
    let answer = send(
        &router,
        Method::POST,
        "/tokens",
        Some(json!({"name": "missing", "device_id": "ff".repeat(32), "tools": ["files.read"]})),
        Some(admin),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.body["error"], "unknown_device");
}

// ---------------------------------------------------------------------------
// Workspace, members, mesh, tools
// ---------------------------------------------------------------------------

#[tokio::test]
async fn workspace_read_policy_grants_services_shares_and_mesh_write_through() {
    let fixture = Fixture::new("serve-workspace", None).await;
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_b, None);
    let router = summrise_control::serve::router(fixture.state.clone());
    let admin = fixture.admin();

    // Read view.
    let answer = send(
        &router,
        Method::GET,
        "/workspace",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body["id"], fixture.workspace_id.as_hex());
    assert_eq!(answer.body["policy"], "open");
    assert_eq!(answer.body["principals"], 1);
    assert_eq!(answer.body["granted"], json!([]));

    // Invalid policy: 400 audited, nothing changes.
    let answer = send(
        &router,
        Method::POST,
        "/workspace/policy",
        Some(json!({"policy": "Strict"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["error"], "invalid_policy");

    // Policy strict, then grant A: both 200 with the new view.
    let answer = send(
        &router,
        Method::POST,
        "/workspace/policy",
        Some(json!({"policy": "strict"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["policy"], "strict");
    let answer = send(
        &router,
        Method::POST,
        "/workspace/grants",
        Some(json!({"device_id": fixture.device_a})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["granted"], json!([fixture.device_a]));
    let answer = send(
        &router,
        Method::POST,
        "/workspace/grants/revoke",
        Some(json!({"device_id": fixture.device_a})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body["granted"], json!([]));

    // Service ACL: grant, revoke; invalid service and device refused.
    let answer = send(
        &router,
        Method::POST,
        "/workspace/services",
        Some(json!({"device_id": fixture.device_a, "service": "files.read"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(
        answer.body["service_grants"][0]["device_id"],
        fixture.device_a
    );
    assert_eq!(answer.body["service_grants"][0]["service"], "files.read");
    let answer = send(
        &router,
        Method::POST,
        "/workspace/services",
        Some(json!({"device_id": fixture.device_a, "service": "Bad Name"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    let answer = send(
        &router,
        Method::POST,
        "/workspace/services",
        Some(json!({"device_id": "ff".repeat(32), "service": "files.read"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert!(
        answer.status == StatusCode::NOT_FOUND || answer.status == StatusCode::BAD_REQUEST,
        "{:?}",
        answer.body
    );
    let answer = send(
        &router,
        Method::POST,
        "/workspace/services/revoke",
        Some(json!({"device_id": fixture.device_a, "service": "files.read"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);

    // Shares: invalid peer (self, malformed), valid share, revoke, invalid share id.
    let peer = "cd".repeat(16);
    for (body, status) in [
        (
            json!({"peer": fixture.workspace_id.as_hex(), "device_id": fixture.device_a, "service": "files.read"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"peer": "not-hex", "device_id": fixture.device_a, "service": "files.read"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"peer": peer, "device_id": fixture.device_a, "service": "Bad Name"}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let answer = send(
            &router,
            Method::POST,
            "/workspace/shares",
            Some(body),
            Some(admin.clone()),
            &[],
        )
        .await;
        assert_eq!(answer.status, status, "{:?}", answer.body);
    }
    let answer = send(
        &router,
        Method::POST,
        "/workspace/shares",
        Some(json!({"peer": peer, "device_id": fixture.device_a, "service": "files.read"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let share_id = answer.body["shares"][0]["id"]
        .as_str()
        .expect("share id")
        .to_owned();
    let answer = send(
        &router,
        Method::POST,
        "/workspace/shares/revoke",
        Some(json!({"id": "nope"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert!(answer.status.is_client_error(), "{:?}", answer.body);
    let answer = send(
        &router,
        Method::POST,
        "/workspace/shares/revoke",
        Some(json!({"id": share_id})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);

    // Workspace mesh: read default; set valid; read shows configured + pins; invalid config 400;
    // clear returns to unconfigured.
    let answer = send(
        &router,
        Method::GET,
        "/workspace/mesh",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body["configured"], false);
    let invalid = send(
        &router,
        Method::POST,
        "/workspace/mesh",
        Some(json!({"broker": "not a url"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert!(invalid.status.is_client_error(), "{:?}", invalid.body);
    let pin = hex::encode(&fixture.root_vk().to_bytes());
    let answer = send(
        &router,
        Method::POST,
        "/workspace/mesh",
        Some(json!({"broker": "https://broker.example.com", "pins": [pin]})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["configured"], true);
    assert_eq!(answer.body["broker"], "https://broker.example.com");
    assert_eq!(answer.body["pins"], json!([pin]));
    let answer = send(
        &router,
        Method::GET,
        "/workspace/mesh",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.body["configured"], true);
    assert_eq!(answer.body["pins"], json!([pin]));
    let answer = send(
        &router,
        Method::DELETE,
        "/workspace/mesh",
        None,
        Some(admin),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["configured"], false);

    // Each workspace write left its own audit row; share/ACL changes are audited by the store.
    let rows = fixture.rows().await;
    assert!(rows.iter().any(|r| r["kind"] == "workspace.policy"));
    assert!(rows
        .iter()
        .any(|r| r["kind"] == "workspace.epoch" || r["kind"] == "workspace.grant"));
    assert!(rows.iter().any(|r| r["kind"] == "workspace.mesh"));
}

#[tokio::test]
async fn members_role_and_remove_bump_the_epoch_and_surface_a_stale_principal() {
    let fixture = Fixture::new("serve-members", None).await;
    let router = summrise_control::serve::router(fixture.state.clone());
    let admin = fixture.admin();

    // List: one owner/admin principal materialised.
    let answer = send(
        &router,
        Method::GET,
        "/members",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body["principals"], 1);
    assert_eq!(answer.body["members"][0]["role"], "admin");
    assert_eq!(
        answer.body["members"][0]["principal"],
        fixture.admin().principal_id
    );

    // Join codes: admin mints for member/operator; "admin" is refused; invalid role too.
    let answer = send(
        &router,
        Method::POST,
        "/members/join-codes",
        Some(json!({"role": "operator"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert!(answer.body["code"].as_str().is_some());
    assert!(answer.body["expires_at_ms"].as_u64().is_some());
    for role in ["admin", "nonsense"] {
        let answer = send(
            &router,
            Method::POST,
            "/members/join-codes",
            Some(json!({"role": role})),
            Some(admin.clone()),
            &[],
        )
        .await;
        assert_eq!(
            answer.status,
            StatusCode::BAD_REQUEST,
            "{role}: {:?}",
            answer.body
        );
        assert_eq!(answer.body["error"], "invalid_role");
    }
    assert!(fixture
        .rows()
        .await
        .iter()
        .any(|r| r["kind"] == "workspace.join_code"));

    // Seed a joined member directly, then promote to operator: 200, epoch 2, member row moved.
    let member_id = PrincipalId::from_hex(&fixture.member_id).unwrap();
    {
        let mut workspace = fixture.role.workspace();
        workspace
            .join_member(
                Member {
                    principal: member_id,
                    role: Role::Member,
                    joined_at_ms: NOW - 5_000,
                    label: Some("ops".into()),
                },
                &fixture.cfg.control_dir,
            )
            .unwrap_or_else(|_| panic!("member joins"));
        *fixture.role.workspace.lock().unwrap() = workspace;
    }
    let answer = send(
        &router,
        Method::GET,
        "/members",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.body["principals"], 2);
    assert!(answer.body["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["principal"] == fixture.member_id && m["role"] == "member"));

    // Owner is immutable.
    let answer = send(
        &router,
        Method::POST,
        &format!("/members/{}/role", fixture.admin().principal_id),
        Some(json!({"role": "member"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "owner_immutable");

    // An epoch-2 subkey certificate is available on disk: the bump reloads it and publishes
    // the epoch-2 control fact through the sink.
    fixture.install_epoch_certificate(2);
    let answer = send(
        &router,
        Method::POST,
        &format!("/members/{}/role", fixture.member_id),
        Some(json!({"role": "operator"})),
        Some(admin.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(fixture.role.grant_epoch(), 2);
    let row = answer.body["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["principal"] == fixture.member_id)
        .unwrap();
    assert_eq!(row["role"], "operator");
    assert_eq!(answer.body["principals"], 2);
    // The fact sink saw the epoch move.
    assert!(fixture.facts.kinds().contains(&ControlFactKind::Epoch));
    // The old epoch-1 verified principal is now stale at every route.
    let stale_member = VerifiedPrincipal {
        workspace: fixture.workspace_id.as_hex(),
        principal_id: fixture.member_id.clone(),
        role: ClaimRole::Operator,
        epoch: 1,
        expires_at_ms: NOW + 60_000,
    };
    let answer = send(
        &router,
        Method::GET,
        "/members",
        None,
        Some(stale_member),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["error"], "stale_epoch");

    // Invalid target id and invalid role are 400; an unknown target is 404 no_such_member.
    let current_admin = fixture.admin();
    for (target, role, status, code) in [
        (
            "zz".to_owned(),
            "operator",
            StatusCode::BAD_REQUEST,
            "invalid_principal_id",
        ),
        (
            fixture.member_id.clone(),
            "root",
            StatusCode::BAD_REQUEST,
            "invalid_role",
        ),
        (
            "ff".repeat(16),
            "member",
            StatusCode::NOT_FOUND,
            "no_such_member",
        ),
    ] {
        let answer = send(
            &router,
            Method::POST,
            &format!("/members/{target}/role"),
            Some(json!({"role": role})),
            Some(current_admin.clone()),
            &[],
        )
        .await;
        assert_eq!(answer.status, status, "{target}/{role}: {:?}", answer.body);
        assert_eq!(answer.body["error"], code);
    }

    // Removing the member succeeds with 204 and bumps to epoch 3; removing again is 404.
    let admin_epoch2 = VerifiedPrincipal {
        workspace: fixture.workspace_id.as_hex(),
        principal_id: fixture.admin().principal_id,
        role: ClaimRole::Admin,
        epoch: 2,
        expires_at_ms: NOW + 60_000,
    };
    let answer = send(
        &router,
        Method::POST,
        &format!("/members/{}/remove", fixture.member_id),
        None,
        Some(admin_epoch2.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{:?}", answer.body);
    assert_eq!(fixture.role.grant_epoch(), 3);
    let answer = send(
        &router,
        Method::GET,
        "/members",
        None,
        Some(admin_epoch2),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["error"], "stale_epoch");
    let admin_epoch3 = VerifiedPrincipal {
        workspace: fixture.workspace_id.as_hex(),
        principal_id: fixture.admin().principal_id,
        role: ClaimRole::Admin,
        epoch: 3,
        expires_at_ms: NOW + 60_000,
    };
    let answer = send(
        &router,
        Method::GET,
        "/members",
        None,
        Some(admin_epoch3.clone()),
        &[],
    )
    .await;
    assert_eq!(answer.body["principals"], 1);
    let answer = send(
        &router,
        Method::POST,
        &format!("/members/{}/remove", fixture.member_id),
        None,
        Some(admin_epoch3),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.body["error"], "no_such_member");
}

#[tokio::test]
async fn tools_mesh_and_fleet_mesh_report_the_registry_and_the_readiness_seam() {
    let fixture = Fixture::new("serve-mesh", Some("http://127.0.0.1:8080")).await;
    fixture.seed_device(&fixture.device_a, Some("alpha"));
    let router = summrise_control::serve::router(fixture.state.clone());

    // Tools: the static registry list, each row name/destructive/description.
    let answer = send(
        &router,
        Method::GET,
        "/tools",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let tools = answer.body.as_array().expect("tools array");
    assert!(tools
        .iter()
        .any(|t| t["name"] == "files.read" && t["destructive"] == false));
    assert!(tools
        .iter()
        .any(|t| t["name"] == "files.write" && t["destructive"] == true));
    let registry_count: usize = summrise_core::registry::CAPABILITIES
        .iter()
        .map(|c| c.tools.len())
        .sum();
    assert_eq!(tools.len(), registry_count);

    // Mesh: configured broker + no readiness source -> typed offline, never reachable.
    let answer = send(
        &router,
        Method::GET,
        "/mesh",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body["configured"], true);
    assert_eq!(answer.body["broker"], "http://127.0.0.1:8080");
    assert_eq!(answer.body["brokers"][0]["reachable"], false);
    assert_eq!(answer.body["pinned"], false);

    // Seam says reachable: the answer reports it.
    fixture
        .mesh
        .set_health(Some(vec![summrise_control::serve::BrokerHealth {
            url: "http://127.0.0.1:8080".into(),
            reachable: true,
        }]));
    let answer = send(
        &router,
        Method::GET,
        "/mesh",
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.body["brokers"][0]["reachable"], true);

    // Fleet mesh: unknown device 404; no seam source -> typed offline; seam reachable -> counts.
    let answer = send(
        &router,
        Method::GET,
        &format!("/fleet/{}/mesh", "ff".repeat(32)),
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.body["error"], "unknown_device");
    fixture.mesh.set_health(None);
    let answer = send(
        &router,
        Method::GET,
        &format!("/fleet/{}/mesh", fixture.device_a),
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body["configured"], true);
    assert_eq!(answer.body["reachable"], false);
    assert_eq!(answer.body["candidates"], 0);
    fixture
        .mesh
        .set_device(Some(summrise_control::serve::DeviceMeshView::Reachable {
            candidates: 3,
            brokers: vec![summrise_control::serve::BrokerHealth {
                url: "http://127.0.0.1:8080".into(),
                reachable: true,
            }],
        }));
    let answer = send(
        &router,
        Method::GET,
        &format!("/fleet/{}/mesh", fixture.device_a),
        None,
        Some(fixture.member()),
        &[],
    )
    .await;
    assert_eq!(answer.body["reachable"], true);
    assert_eq!(answer.body["candidates"], 3);
    assert_eq!(answer.body["brokers"][0]["reachable"], true);

    // A stored/broker value that does not parse is refused whole: 502, no endpoint probed.
    let bad = Fixture::new("serve-mesh-bad", Some("not a url")).await;
    let answer = send(
        &summrise_control::serve::router(bad.state.clone()),
        Method::GET,
        "/mesh",
        None,
        Some(bad.member()),
        &[],
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_GATEWAY, "{:?}", answer.body);
    assert_eq!(answer.body["error"], "invalid_broker_configuration");

    // An unconfigured hub answers configured:false for both routes.
    let bare = Fixture::new("serve-mesh-bare", None).await;
    let bare_router = summrise_control::serve::router(bare.state.clone());
    let answer = send(
        &bare_router,
        Method::GET,
        "/mesh",
        None,
        Some(bare.member()),
        &[],
    )
    .await;
    assert_eq!(answer.body["configured"], false);
    bare.seed_device(&bare.device_a, None);
    let answer = send(
        &bare_router,
        Method::GET,
        &format!("/fleet/{}/mesh", bare.device_a),
        None,
        Some(bare.member()),
        &[],
    )
    .await;
    assert_eq!(
        answer.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{:?}",
        answer.body
    );
    assert_eq!(answer.body["error"], "no_mesh_broker");
}

// ---------------------------------------------------------------------------
// route_for_browser (the peer door's replacement)
// ---------------------------------------------------------------------------

fn service(name: &str) -> ServiceName {
    ServiceName::parse(name).expect("service name")
}

#[tokio::test]
async fn route_for_browser_resolves_service_policy_revocation_and_candidates() {
    let fixture = Fixture::new("serve-route", Some("http://127.0.0.1:8080")).await;
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_b, None);
    fixture
        .state
        .register_services(&fixture.device_a, &service_names(&["files.read"]))
        .unwrap();
    fixture
        .state
        .register_services(&fixture.device_b, &service_names(&["files.read"]))
        .unwrap();
    let files = service("files.read");
    let workspace = fixture.workspace_id.as_hex();

    // Two admitted holders: AmbiguousService with the bounded candidate list in the error? The
    // refusal is fieldless; the caller must name one.
    let request = BrowserRouteRequest {
        workspace: &workspace,
        role: Role::Admin,
        service: &files,
        device: None,
        now_ms: NOW,
    };
    assert_eq!(
        summrise_control::serve::route_for_browser(&fixture.state, request).await,
        Err(BrowserRouteRefusal::AmbiguousService)
    );
    assert_eq!(
        BrowserRouteRefusal::AmbiguousService.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        BrowserRouteRefusal::AmbiguousService.code(),
        "ambiguous_service"
    );

    // Naming one holder resolves it, but no broker candidates answer -> Unavailable (503).
    let named = BrowserRouteRequest {
        workspace: &workspace,
        role: Role::Admin,
        service: &files,
        device: Some(&fixture.device_a),
        now_ms: NOW,
    };
    assert_eq!(
        summrise_control::serve::route_for_browser(&fixture.state, named).await,
        Err(BrowserRouteRefusal::Unavailable)
    );
    fixture.broker.answer(vec![
        candidate(summrise_mesh::CandidateKind::Udp, "192.0.2.10:41000"),
        candidate(summrise_mesh::CandidateKind::Tcp, "192.0.2.10:41001"),
    ]);
    let routed = summrise_control::serve::route_for_browser(
        &fixture.state,
        BrowserRouteRequest {
            workspace: &workspace,
            role: Role::Admin,
            service: &files,
            device: Some(&fixture.device_a),
            now_ms: NOW + 1_000,
        },
    )
    .await
    .expect("a named admitted holder gets a route");
    assert_eq!(routed.target.wire_id, fixture.device_a);
    let route = routed.envelope();
    assert_eq!(route.route_grant.caller, fixture.hub_id);
    assert_eq!(route.route_grant.target, fixture.device_a);
    assert_eq!(route.route_grant.workspace, workspace);
    assert_eq!(route.route_grant.service.scheme, UriScheme::Mcp);
    assert_eq!(route.route_grant.service.name.as_str(), fixture.device_a);
    assert_eq!(route.route_grant.id.len(), 16);
    assert_eq!(route.route_grant.issued_at_ms, NOW + 1_000);
    assert_eq!(route.route_grant.expires_at_ms, NOW + 31_000);
    assert_eq!(route.route_grant.grant_epoch, 1);
    assert_eq!(route.route_grant.candidates.len(), 2);
    let certificate = routed.certificate().expect("subkey certificate");
    assert_eq!(certificate.epoch, 1);
    certificate
        .verify_root_signature(&fixture.root_vk())
        .unwrap();
    let signature = ed25519_dalek::Signature::from_bytes(
        &hex::decode_64(&route.signature).expect("signature hex"),
    );
    certificate
        .public_key()
        .unwrap()
        .verify_strict(route.canonical_message().as_bytes(), &signature)
        .expect("the route verifies under the epoch subkey");

    // A named device that does not offer the service: Unknown.
    let mismatch = BrowserRouteRequest {
        workspace: &workspace,
        role: Role::Admin,
        service: &files,
        device: Some(&fixture.hub_id),
        now_ms: NOW,
    };
    assert_eq!(
        summrise_control::serve::route_for_browser(&fixture.state, mismatch).await,
        Err(BrowserRouteRefusal::Unknown)
    );
    // A service nobody offers: Unknown.
    let absent = service("notes.read");
    let unknown = BrowserRouteRequest {
        workspace: &workspace,
        role: Role::Admin,
        service: &absent,
        device: None,
        now_ms: NOW,
    };
    assert_eq!(
        summrise_control::serve::route_for_browser(&fixture.state, unknown).await,
        Err(BrowserRouteRefusal::Unknown)
    );

    // A member may not call services; a foreign workspace is refused closed.
    let member = BrowserRouteRequest {
        workspace: &workspace,
        role: Role::Member,
        service: &files,
        device: Some(&fixture.device_a),
        now_ms: NOW,
    };
    assert_eq!(
        summrise_control::serve::route_for_browser(&fixture.state, member).await,
        Err(BrowserRouteRefusal::CallerRefused)
    );
    let foreign_ws = "cd".repeat(16);
    let foreign = BrowserRouteRequest {
        workspace: &foreign_ws,
        role: Role::Admin,
        service: &files,
        device: Some(&fixture.device_a),
        now_ms: NOW,
    };
    assert_eq!(
        summrise_control::serve::route_for_browser(&fixture.state, foreign).await,
        Err(BrowserRouteRefusal::CallerRefused)
    );

    // Strict workspace without a grant: both holders are refused closed as PolicyDenied;
    // with a grant on A, naming A resolves and the unnamed case has one holder.
    let policy = send(
        &summrise_control::serve::router(fixture.state.clone()),
        Method::POST,
        "/workspace/policy",
        Some(json!({"policy": "strict"})),
        Some(fixture.admin()),
        &[],
    )
    .await;
    assert_eq!(policy.status, StatusCode::OK);
    let strict = BrowserRouteRequest {
        workspace: &workspace,
        role: Role::Admin,
        service: &files,
        device: None,
        now_ms: NOW,
    };
    assert_eq!(
        summrise_control::serve::route_for_browser(&fixture.state, strict).await,
        Err(BrowserRouteRefusal::PolicyDenied)
    );
    assert_eq!(
        BrowserRouteRefusal::PolicyDenied.code(),
        "workspace_policy_denied"
    );
    let grant = send(
        &summrise_control::serve::router(fixture.state.clone()),
        Method::POST,
        "/workspace/grants",
        Some(json!({"device_id": fixture.device_a})),
        Some(fixture.admin()),
        &[],
    )
    .await;
    assert_eq!(grant.status, StatusCode::OK);
    let admitted = summrise_control::serve::route_for_browser(
        &fixture.state,
        BrowserRouteRequest {
            workspace: &workspace,
            role: Role::Admin,
            service: &files,
            device: None,
            now_ms: NOW + 2_000,
        },
    )
    .await
    .expect("one admitted holder resolves without naming it");
    assert_eq!(admitted.target.wire_id, fixture.device_a);

    // A revoked holder gets no route: Revoked.
    fixture
        .role
        .revoke_peer(&fixture.device_a, 1, NOW + 3_000)
        .unwrap();
    let revoked = BrowserRouteRequest {
        workspace: &workspace,
        role: Role::Admin,
        service: &files,
        device: Some(&fixture.device_a),
        now_ms: NOW + 4_000,
    };
    assert_eq!(
        summrise_control::serve::route_for_browser(&fixture.state, revoked).await,
        Err(BrowserRouteRefusal::Revoked)
    );
    assert_eq!(BrowserRouteRefusal::Revoked.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn route_for_principal_and_target_check_epoch_and_route_ttl_and_health_facts() {
    let fixture = Fixture::new("serve-route2", Some("http://127.0.0.1:8080")).await;
    fixture.seed_device(&fixture.device_a, None);
    fixture
        .state
        .register_services(&fixture.device_a, &service_names(&["files.read"]))
        .unwrap();
    fixture.broker.answer(vec![candidate(
        summrise_mesh::CandidateKind::Udp,
        "192.0.2.10:41000",
    )]);
    let files = service("files.read");

    // route_for_principal: a verified admin principal routes; a stale principal is refused.
    let principal = fixture.admin();
    let routed =
        summrise_control::serve::route_for_principal(&fixture.state, &principal, &files, None, NOW)
            .await
            .expect("principal route");
    assert_eq!(routed.target.wire_id, fixture.device_a);
    let mut stale = principal.clone();
    stale.epoch = 0;
    assert_eq!(
        summrise_control::serve::route_for_principal(&fixture.state, &stale, &files, None, NOW)
            .await,
        Err(BrowserRouteRefusal::CallerRefused)
    );
    // An operator may call services; a member may not.
    let mut operator = principal.clone();
    operator.role = ClaimRole::Operator;
    assert!(summrise_control::serve::route_for_principal(
        &fixture.state,
        &operator,
        &files,
        None,
        NOW
    )
    .await
    .is_ok());
    let mut member = principal.clone();
    member.role = ClaimRole::Member;
    assert_eq!(
        summrise_control::serve::route_for_principal(&fixture.state, &member, &files, None, NOW)
            .await,
        Err(BrowserRouteRefusal::CallerRefused)
    );

    // route_for_target: a known registered target issues; unknown target or revoked target is
    // Unavailable; route ttl is config-driven (default 30 s).
    let target = summrise_control::token::DeviceRef {
        wire_id: fixture.device_a.clone(),
        name: None,
        peer_id: fixture.device_a.clone(),
    };
    let route = summrise_control::serve::route_for_target(&fixture.state, &target, NOW)
        .await
        .expect("target route");
    assert_eq!(route.envelope.route_grant.expires_at_ms, NOW + 30_000);
    let unknown = summrise_control::token::DeviceRef {
        wire_id: "ff".repeat(32),
        name: None,
        peer_id: "ff".repeat(32),
    };
    assert_eq!(
        summrise_control::serve::route_for_target(&fixture.state, &unknown, NOW).await,
        Err(summrise_control::serve::RouteIssueRefusal::Unavailable)
    );

    // Epoch bump with no N+1 subkey: route issuance refuses closed (Unavailable), never a
    // root-signed route.
    fixture.seed_device(&fixture.device_b, None);
    fixture
        .role
        .remove_device(&fixture.device_b, NOW + 1_000, fixture.audit.as_ref())
        .await
        .expect("removal bumps the epoch");
    assert_eq!(fixture.role.grant_epoch(), 2);
    assert_eq!(
        summrise_control::serve::route_for_target(&fixture.state, &target, NOW + 2_000).await,
        Err(summrise_control::serve::RouteIssueRefusal::Unavailable),
        "a stale epoch subkey must not fall back to the root"
    );

    // Health facts: registry/presence counts, features, status ok; absent() for an unopened hub.
    let health = fixture.state.health_facts();
    assert_eq!(health.status, "ok");
    assert_eq!(health.devices, 2, "hub + alpha");
    assert_eq!(health.online, 0);
    assert_eq!(health.features.assertion, 1);
    assert_eq!(health.features.service_uri, 1);
    assert_eq!(health.features.resolve, 1);
    assert_eq!(health.features.data_plane, 1);
    assert_eq!(health.features.presence_view, 0);
    assert_eq!(health.features.control_ack, 0);
    fixture.presence.online(&fixture.device_a);
    assert_eq!(fixture.state.health_facts().online, 1);
    let absent = summrise_control::serve::HealthFacts::absent();
    assert_eq!(absent.status, "ok");
    assert_eq!(absent.features.assertion, 0);
    assert_eq!(absent.devices, 0);
    assert_eq!(absent.online, 0);
    assert_eq!(absent.control_pending, 0);
    assert_eq!(absent.control_stuck, 0);
    // Serialized feature names match the wire contract.
    let value = serde_json::to_value(&health).unwrap();
    for key in [
        "assertion",
        "service_uri",
        "resolve",
        "data_plane",
        "presence_view",
        "control_ack",
    ] {
        assert!(
            value["features"].get(key).is_some(),
            "missing feature {key}: {value:?}"
        );
    }
}

#[tokio::test]
async fn api_error_is_console_wire_compatible_and_exported_at_the_crate_root() {
    // The console's ApiError is the crate-root re-export S4b/S4 consumers name.
    let error: summrise_control::ApiError = ApiError::forbidden("workspace_policy_denied");
    assert_eq!(error.status(), StatusCode::FORBIDDEN);
    assert_eq!(error.code(), "workspace_policy_denied");
    let (status, body) = body_of(error).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "workspace_policy_denied");
    let retry = ApiError::too_many("too_many_codes").retrying(5_000);
    let (status, body) = body_of(retry).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["retry_after_ms"], 5_000);
    // `saying` adds a human sentence; the machine code stays closed.
    let said = ApiError::bad_request("unknown_tool").saying("pick another tool");
    let (status, body) = body_of(said).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "unknown_tool");
    assert_eq!(body["message"], "pick another tool");
}

/// Read one error response's status, JSON body and headers.
async fn body_of(error: ApiError) -> (StatusCode, Value) {
    use axum::response::IntoResponse as _;
    let response = error.into_response();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let _ = headers;
    (status, body)
}
