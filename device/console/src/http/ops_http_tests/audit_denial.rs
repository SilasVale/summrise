//! The audit, principal and denial tests: what an ops line attributes, how the denial
//! log bounds an anonymous flood, and which actor label is written.

use super::*;

/// The heartbeat is a host push, not an anonymous one: its Bearer must verify as a principal,
/// the audit attributes the row to that principal, and the client's `trace` is not an identity.
#[tokio::test]
async fn heartbeat_requires_a_verified_principal_and_audits_the_derived_actor() {
    let mut console = real_console();
    Arc::get_mut(&mut console.inner)
        .expect("the test owns the only console handle")
        .ops
        .mode = ops::OpsMode::Relay;
    let router = console.router();
    let operator = session_bearer(&console).await;
    let payload = r#"{"step":7,"host":"10.0.0.9","phase":"running","trace":"attacker-trace"}"#;

    let post = |auth: Option<HeaderValue>| {
        let mut request = Request::builder()
            .method("POST")
            .uri("/ops/heartbeat")
            .header("content-type", "application/json");
        if let Some(value) = auth {
            request = request.header("authorization", value);
        }
        request.body(Body::from(payload.to_owned())).unwrap()
    };

    let missing = router.clone().oneshot(post(None)).await.unwrap();
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    let invalid = router
        .clone()
        .oneshot(post(Some(HeaderValue::from_static("Bearer not-a-token"))))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::UNAUTHORIZED);
    let accepted = router.oneshot(post(Some(operator))).await.unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);

    let audit = record_lines(&console, "audit");
    let heartbeat = audit
        .iter()
        .find(|line| line["kind"] == json!("ops_heartbeat"))
        .expect("the accepted heartbeat is audited");
    assert_eq!(heartbeat["actor"], json!("session"));
    assert!(
        heartbeat.get("trace").is_none(),
        "the client trace is not an identity: {heartbeat}"
    );
    assert!(
        !audit
            .iter()
            .any(|line| line["trace"] == json!("attacker-trace")),
        "an attacker trace never reaches the audit: {audit:?}"
    );
    let denials = record_lines(&console, "denials");
    assert_eq!(
        denials.len(),
        2,
        "each rejected credential is one denial line: {denials:?}"
    );
    assert!(denials.iter().all(|line| line["kind"] == json!("denied")));
}

/// F-F: every ops audit line attributes the action to the authenticated principal, in the
/// bounded `Operator::label` vocabulary, and a header cannot choose that actor.
#[tokio::test]
async fn ops_audit_lines_attribute_the_authenticated_principal() {
    let mut console = real_console();
    let key = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
    let device_id = crate::hex::encode(&key.verifying_key().to_bytes());
    {
        let inner =
            Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
        inner.ops.mode = ops::OpsMode::Local;
        inner.ops_policy.takeover = true;
    }
    lock(&console.inner.devices)
        .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
        .expect("the test device registers");
    let router = console.router();
    let operator = session_bearer(&console).await;

    let view = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/ops/query?limit=5")
                .header("authorization", operator.clone())
                // Inert without `--trusted-proxy`: it may not become the audit actor.
                .header("x-summrise-ops-viewer", "evil")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(view.status(), StatusCode::OK);

    let takeover = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/ops/takeover")
                .header("authorization", operator)
                .header("content-type", "application/json")
                .header("x-summrise-ops-viewer", "evil")
                .body(Body::from(format!(
                    r#"{{"target":"{device_id}","lease_ms":30000,"confirm":true}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(takeover.status(), StatusCode::OK);

    let audit = record_lines(&console, "audit");
    let view = audit
        .iter()
        .find(|line| line["kind"] == json!("ops_view"))
        .expect("the read is audited");
    assert_eq!(view["actor"], json!("session"));
    let takeover = audit
        .iter()
        .find(|line| line["kind"] == json!("ops_takeover"))
        .expect("the takeover is audited");
    assert_eq!(takeover["actor"], json!("session"));
    assert!(
        audit.iter().all(|line| line["actor"] != json!("evil")),
        "a viewer header never becomes the audit actor: {audit:?}"
    );
}

/// F-D: an anonymous flood is refused into the denial log, bounded there, and never touches
/// the operator's audit history -- including `/ops/health`, the one anonymous route that
/// answers instead of refusing.
#[tokio::test]
async fn anonymous_ops_flood_is_bounded_by_the_denial_log() {
    let console = real_console();
    let router = console.router();
    let before = record_lines(&console, "audit");
    // One round probes every declared route and refuses on all but health; 14 rounds is
    // past the 100-line window without making the test spend a minute under load.
    for _ in 0..14 {
        for route in ops::OPS_ROUTES {
            for method in route.methods {
                let response = router
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(*method)
                            .uri(route.path)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                if route.path == "/ops/health" {
                    assert_eq!(
                        response.status(),
                        StatusCode::OK,
                        "health is the anonymous diagnostic"
                    );
                } else {
                    assert_eq!(
                        response.status(),
                        StatusCode::UNAUTHORIZED,
                        "{} is refused without a credential",
                        route.path
                    );
                }
            }
        }
    }
    assert_eq!(
        record_lines(&console, "audit"),
        before,
        "unauthenticated traffic never rotates the audit history"
    );
    let denials = record_lines(&console, "denials");
    let cap = crate::denials::DENIALS_PER_WINDOW as usize;
    let window = crate::denials::DENIAL_WINDOW_MS;
    assert!(
        denials.len() >= cap,
        "the flood is past the cap, so the cap was exercised: {}",
        denials.len()
    );
    // The bound is per window, not per file: a flood that spans a window boundary may leave
    // two windows' lines. The writer opens each window with a 429 summary line, so the lines
    // after each summary are exactly one window's.
    let mut in_window = 0;
    for line in &denials {
        if line["status"] == json!(429) {
            // The summary of the window that just ended; the next line opens a new window.
            in_window = 0;
            continue;
        }
        in_window += 1;
        assert!(
            in_window <= cap,
            "at most {cap} denial lines per {window} ms window, saw {in_window}: {denials:?}"
        );
    }
    assert!(denials.iter().all(|line| line["kind"] == json!("denied")));
    assert!(
        denials
            .iter()
            .any(|line| line["status"] == json!(401) && line["detail"] == json!("unauthorized")),
        "the refusal is the evidence: {denials:?}"
    );
}

/// F-F: the actor is bounded. `Operator::label` truncates any verified identity to 128
/// characters, and the audit carries that label, never client text.
#[test]
fn the_audit_actor_label_is_bounded() {
    let operator = |via, email| Operator {
        email,
        via,
        role: Role::Admin,
        principal: PrincipalId::OWNER,
    };
    for (via, email) in [
        ("access", "a".repeat(500)),
        ("proxy", "p".repeat(500)),
        ("access", "x@example.com".to_owned()),
    ] {
        let label = operator(via, Some(email)).label();
        assert!(label.chars().count() <= 128, "bounded: {label}");
    }
    assert_eq!(operator("session", None).label(), "session");
    assert_eq!(
        operator("access", Some("x@example.com".to_owned())).label(),
        "access:x@example.com"
    );
}

/// F-H: `ops:audit:read` was declared but never enforced, so it was removed. Neither viewer
/// path may mint it again: the trusted-proxy header is canonicalised against a fixed
/// vocabulary, and the principal path is a function of the policy's two booleans.
#[test]
fn the_retired_audit_grant_is_unreachable() {
    let request = Request::builder()
        .header(
            "x-summrise-ops-capability",
            "ops:audit:read,audit:read,ops:view,ops:view:redacted,ops:takeover,agent:heartbeat",
        )
        .body(())
        .unwrap();
    assert_eq!(
        ops::Viewer::from_headers(request.headers()).grants,
        vec![
            ops::Viewer::VIEW.to_owned(),
            ops::Viewer::REDACTED.to_owned(),
            ops::Viewer::TAKEOVER.to_owned(),
            ops::Viewer::HEARTBEAT.to_owned(),
        ],
        "a header asserting every known grant still mints no audit grant"
    );
    let operator = Operator {
        email: None,
        via: "session",
        role: Role::Admin,
        principal: PrincipalId::OWNER,
    };
    for (view, takeover) in [(false, false), (true, false), (false, true), (true, true)] {
        let viewer = ops::Viewer::from_principal(&operator, &OpsPolicy { view, takeover });
        assert!(
            !viewer
                .grants
                .iter()
                .any(|grant| grant.starts_with("ops:audit")),
            "no principal policy mints an audit grant: {:?}",
            viewer.grants
        );
    }
}

/// F-F: the sweep. Every route in the declared table goes through the gate, and every audit
/// line any of them writes names the one bounded principal actor -- never a header.
#[tokio::test]
async fn every_ops_route_audits_the_bounded_principal_actor() {
    let mut console = real_console();
    let key = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
    let device_id = crate::hex::encode(&key.verifying_key().to_bytes());
    {
        let inner =
            Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
        inner.ops.mode = ops::OpsMode::Local;
        inner.ops_policy = OpsPolicy {
            view: true,
            takeover: true,
        };
    }
    lock(&console.inner.devices)
        .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
        .expect("the test device registers");
    {
        let mut buffer = console.inner.ops.buffer.lock().unwrap();
        buffer.push(&json!({
            "source":"device_journal","boot":"b1","device":"dev-a","seq":1,
            "kind":"agent.step","ui_card":"agent_step","device_id":"dev-a"
        }));
    }
    let router = console.router();
    let operator = session_bearer(&console).await;
    let before = record_lines(&console, "audit").len();

    for route in ops::OPS_ROUTES {
        for method in route.methods {
            // The one POST each door needs to reach its handler; the gate audits first.
            let body = match route.path {
                "/ops/capability" => "{}".to_owned(),
                "/ops/heartbeat" => {
                    r#"{"step":7,"host":"10.0.0.9","phase":"running","trace":"attacker-trace"}"#
                        .to_owned()
                }
                "/ops/takeover" => {
                    format!(r#"{{"target":"{device_id}","lease_ms":30000,"confirm":true}}"#)
                }
                _ => String::new(),
            };
            let mut request = Request::builder()
                .method(*method)
                .uri(route.path)
                .header("authorization", operator.clone())
                // Inert without `--trusted-proxy`: it may never become the audit actor.
                .header("x-summrise-ops-viewer", "evil");
            if *method == "POST" {
                request = request.header("content-type", "application/json");
            }
            let response = router
                .clone()
                .oneshot(request.body(Body::from(body)).unwrap())
                .await
                .expect("the declared route answers");
            assert_ne!(response.status(), StatusCode::NOT_FOUND, "{}", route.path);
        }
    }

    let audit = record_lines(&console, "audit");
    let written = &audit[before..];
    assert_eq!(
        written
            .iter()
            .filter(|line| line["kind"] == json!("ops_view"))
            .count(),
        ops::OPS_ROUTES.len(),
        "the gate audits every declared route: {written:?}"
    );
    for line in written {
        let actor = line["actor"]
            .as_str()
            .unwrap_or_else(|| panic!("every ops line names an actor: {line}"));
        assert_eq!(actor, "session", "{line}");
        assert!(actor.chars().count() <= 128, "the actor is bounded: {line}");
    }
    for kind in ["ops_capability", "ops_heartbeat", "ops_takeover"] {
        assert!(
            written.iter().any(|line| line["kind"] == json!(kind)),
            "{kind} is audited: {written:?}"
        );
    }
    assert!(written.iter().all(|line| line["actor"] != json!("evil")));
}
