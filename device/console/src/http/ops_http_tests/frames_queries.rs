//! The frames door's query validation and the ops rollout modes: the pre-upgrade
//! checks, flag-off bytes, health, local/takeover, and the trusted-proxy header rule.

use super::*;

/// The `mode` query is a pre-upgrade decision: an unsupported value is a 400 that echoes it,
/// and the only supported value falls through to the stub's 501 (this request upgrades
/// nothing).
#[tokio::test]
async fn frames_mode_query_is_validated_before_the_upgrade() {
    let mut console = real_console();
    Arc::get_mut(&mut console.inner)
        .expect("the test owns the only console handle")
        .ops
        .mode = ops::OpsMode::Relay;
    let router = console.router();
    let operator = session_bearer(&console).await;
    let get = |uri: &str| {
        Request::builder()
            .method("GET")
            .uri(uri)
            .header("authorization", operator.clone())
            .header("x-summrise-ops-capability", "ops:view:redacted")
            .body(Body::empty())
            .unwrap()
    };
    let body = |response: Response| async move {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };

    for mode in ["poll", ""] {
        let response = router
            .clone()
            .oneshot(get(&format!("/ops/frames?mode={mode}")))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let value = body(response).await;
        assert_eq!(value["error"], "unsupported_mode");
        assert_eq!(value["mode"], mode);
    }
    let live = router.oneshot(get("/ops/frames?mode=live")).await.unwrap();
    assert_eq!(live.status(), StatusCode::NOT_IMPLEMENTED);
}

/// The target query is validated before the upgrade: the alphabet is a 400, a target other
/// than the fixed one is a 409, and the fixed/absent ones fall through to the stub's 501.
#[tokio::test]
async fn frames_target_query_is_validated_before_the_upgrade() {
    let mut console = real_console_with_frames(Some("ws://127.0.0.1:7738/ops/frames?target=cdp-1"));
    {
        let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
        inner.ops.mode = ops::OpsMode::Relay;
        // Token mode has no configured device, so the target checks stay the only subject.
        inner.ops_frames = ops::frames::FeedRegistry::new(ops::frames::FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames?target=cdp-1".to_owned()),
            Some("server-token".to_owned()),
            None,
        ));
    }
    let router = console.router();
    let operator = session_bearer(&console).await;
    let get = |uri: &str| {
        Request::builder()
            .method("GET")
            .uri(uri)
            .header("authorization", operator.clone())
            .header("x-summrise-ops-capability", "ops:view:redacted")
            .body(Body::empty())
            .unwrap()
    };
    let body = |response: Response| async move {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };

    let invalid = router
        .clone()
        .oneshot(get("/ops/frames?target=a/b"))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body(invalid).await["error"], "target_invalid");

    let fixed = router
        .clone()
        .oneshot(get("/ops/frames?target=cdp-2"))
        .await
        .unwrap();
    assert_eq!(fixed.status(), StatusCode::CONFLICT);
    assert_eq!(body(fixed).await["error"], "target_fixed");

    for uri in ["/ops/frames?target=cdp-1", "/ops/frames"] {
        let allowed = router.clone().oneshot(get(uri)).await.unwrap();
        assert_eq!(
            allowed.status(),
            StatusCode::NOT_IMPLEMENTED,
            "{uri} passes the target checks"
        );
    }
}

/// Flag off: an ops request is refused *after* authentication, and no legacy byte or route
/// changes. An anonymous request gets 401, not the flag's 503 — auth precedes the flag.
#[tokio::test]
async fn flag_off_keeps_legacy_bytes_and_refuses_ops_after_auth() {
    let console = real_console(); // env flag is unset in the test process
    assert_eq!(console.inner.ops.mode, ops::OpsMode::Off);
    let router = console.router();
    let operator = session_bearer(&console).await;
    let body = |response: Response| async move {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };

    let anonymous = router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/ops/query")
                .header("x-summrise-ops-capability", "ops:view:redacted")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body(anonymous).await["error"], "unauthorized");

    let authenticated = router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/ops/query")
                .header("authorization", operator.clone())
                .header("x-summrise-ops-capability", "ops:view:redacted")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(authenticated.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body(authenticated).await["error"], "ops_disabled");

    let legacy_health = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(legacy_health.status(), StatusCode::OK);
    let legacy_events = router
        .oneshot(
            Request::builder()
                .uri("/events")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(legacy_events.status(), StatusCode::UNAUTHORIZED);
}

/// `/health` reports the staged cutover: the requested stage and the plane a call takes. With
/// no route issuer in this build the plane is always the relay, whatever stage is requested.
#[tokio::test]
async fn health_reports_the_cutover_stage_and_the_plane_a_call_takes() {
    let console = real_console();
    let response = console
        .router()
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    let features = &value["features"];
    let stage = features["cutover"].as_u64().expect("the stage is reported");
    assert!(stage <= 2, "0 legacy, 1 shadow, 2 cutover: {value}");
    assert_eq!(
        features["data_plane"],
        json!(0),
        "no route issuer means the relay: {value}"
    );
}

/// Local mounts the ops reads without relay, and the takeover door is authenticated,
/// confirmed and audited before any receipt is returned.
#[tokio::test]
async fn local_mode_serves_ops_and_takeover_needs_auth_and_confirmation() {
    let mut console = real_console();
    {
        let inner =
            Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
        inner.ops.mode = ops::OpsMode::Local;
        // Takeover is an action the server policy grants, not a header claim.
        inner.ops_policy.takeover = true;
    }
    // A takeover target is a device id, so the registry must know it. A real Ed25519 keypair
    // gives a self-certifying id; the channel token hash is irrelevant to this test.
    let key = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
    let device_id = crate::hex::encode(&key.verifying_key().to_bytes());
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
    let body = |response: Response| async move {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let query = router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/ops/query?limit=5")
                .header("authorization", operator.clone())
                .header("x-summrise-ops-capability", "ops:view:redacted")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(query.status(), StatusCode::OK);
    let query = body(query).await;
    assert_eq!(query["events"].as_array().unwrap().len(), 1);
    assert_eq!(query["source_states"]["device"], "live");
    assert_eq!(query["source_states"]["relay"], "down");

    let takeover = |auth: bool, payload: &str| {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/ops/takeover")
            .header("x-summrise-ops-capability", "ops:takeover")
            .header("content-type", "application/json");
        if auth {
            builder = builder.header("authorization", operator.clone());
        }
        builder.body(Body::from(payload.to_owned())).unwrap()
    };
    let confirmed = format!(r#"{{"target":"{device_id}","lease_ms":30000,"confirm":true}}"#);
    let unconfirmed_payload = format!(r#"{{"target":"{device_id}","lease_ms":30000}}"#);
    let anonymous = router
        .clone()
        .oneshot(takeover(false, &confirmed))
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body(anonymous).await["error"], "unauthorized");

    let unconfirmed = router
        .clone()
        .oneshot(takeover(true, &unconfirmed_payload))
        .await
        .unwrap();
    assert_eq!(unconfirmed.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(unconfirmed).await["error"], "confirmation_required");

    let granted = router
        .clone()
        .oneshot(takeover(true, &confirmed))
        .await
        .unwrap();
    assert_eq!(granted.status(), StatusCode::OK);
    let granted = body(granted).await;
    assert_eq!(granted["receipt"]["recorded"]["kind"], "ops_takeover");
    assert_eq!(
        granted["receipt"]["recorded"]["device_id"].as_str(),
        Some(device_id.as_str())
    );
    assert_eq!(granted["device_ack"], "pending");

    // D8: a well-formed target that names no registered device is a 4xx refusal, never a 500.
    let unknown = router
        .clone()
        .oneshot(takeover(
            true,
            r#"{"target":"not-a-registered-device","lease_ms":30000,"confirm":true}"#,
        ))
        .await
        .unwrap();
    assert_eq!(
        unknown.status(),
        StatusCode::FORBIDDEN,
        "an unknown target is refused with a 4xx"
    );
    assert_eq!(body(unknown).await["error"], "invalid_takeover");
}

/// The header that used to *be* the capability is inert: with the policy off, a valid session
/// plus `ops:takeover` is refused before the handler runs.
#[tokio::test]
async fn takeover_header_without_the_policy_is_refused() {
    let mut console = real_console();
    Arc::get_mut(&mut console.inner)
        .expect("the test owns the only console handle")
        .ops
        .mode = ops::OpsMode::Local;
    let router = console.router();
    let operator = session_bearer(&console).await;
    let response = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/ops/takeover")
                .header("authorization", operator)
                .header("x-summrise-ops-capability", "ops:takeover")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"target":"dev-a","lease_ms":30000,"confirm":true}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["error"], "capability_refused");
    // F-F: a refusal is an audit line too, and it carries the same principal actor.
    let audit = record_lines(&console, "audit");
    let denied = audit
        .iter()
        .find(|line| line["kind"] == json!("ops_denied"))
        .expect("the refusal is audited");
    assert_eq!(denied["actor"], json!("session"));
}

/// The legacy headers are believed only from the peer `--trusted-proxy` names; the same header
/// from anywhere else changes nothing.
#[tokio::test]
async fn ops_headers_are_believed_only_from_the_trusted_proxy() {
    let mut console = real_console();
    let trusted: IpAddr = "10.9.8.7".parse().unwrap();
    {
        let inner =
            Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
        inner.ops.mode = ops::OpsMode::Local;
        inner.trusted_proxy = Some(trusted);
    }
    let router = console.router();
    let operator = session_bearer(&console).await;
    let capability = |peer: Option<IpAddr>| {
        let mut request = Request::builder()
            .method("POST")
            .uri("/ops/capability")
            .header("authorization", operator.clone())
            .header("x-summrise-ops-viewer", "evil")
            .header("x-summrise-ops-capability", "ops:takeover ops:view")
            .body(Body::empty())
            .unwrap();
        if let Some(peer) = peer {
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from((peer, 4567))));
        }
        request
    };
    let json_body = |response: Response| async move {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };

    let proxied = router
        .clone()
        .oneshot(capability(Some(trusted)))
        .await
        .unwrap();
    assert_eq!(proxied.status(), StatusCode::OK);
    let proxied = json_body(proxied).await;
    assert_eq!(proxied["viewer"], "evil");
    assert!(proxied["grants"]
        .as_array()
        .unwrap()
        .contains(&json!("ops:takeover")));

    let direct = router.oneshot(capability(None)).await.unwrap();
    assert_eq!(direct.status(), StatusCode::OK);
    let direct = json_body(direct).await;
    assert_eq!(direct["viewer"], "session");
    assert!(!direct["grants"]
        .as_array()
        .unwrap()
        .contains(&json!("ops:takeover")));
}
