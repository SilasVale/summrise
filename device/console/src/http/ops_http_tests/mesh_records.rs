//! The mesh record on the console: the workspace's signed mesh profile, the
//! registration answer that carries it, and the broker trust a client is pinned to.

use super::*;

/// Register one device through the real `/devices` door and return the answer body.
async fn register_a_device(console: &Console, router: Router, seed: u8) -> Value {
    let key = SigningKey::from_bytes(&[seed; 32]);
    let id = crate::hex::encode(key.verifying_key().as_bytes());
    let now = (console.inner.now)();
    let code = lock(&console.inner.codes)
        .issue_for(now, &console.inner.workspace_id())
        .expect("a code")
        .0;
    let message = format!("register\n{id}\n{code}\n{now}");
    let signature = crate::hex::encode(&key.sign(message.as_bytes()).to_bytes());
    let body = json!({
        "id": id,
        "public_key": id.clone(),
        "code": code,
        "ts_ms": now,
        "signature": signature,
    });
    let response = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/devices")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

/// The workspace record is the provisioning source: an admin writes it once, any operator
/// reads it, a delete clears it, and every refusal is the audited workspace shape.
#[tokio::test]
async fn the_workspace_mesh_record_is_admin_written_read_and_cleared() {
    let console = real_console();
    let router = console.router();
    let admin = session_bearer(&console).await;
    let pin = summrise_mesh::Identity::generate().public_hex();
    let call = |method: &str, bearer: HeaderValue, body: Option<Value>| {
        let mut request = Request::builder()
            .method(method)
            .uri("/workspace/mesh")
            .header("authorization", bearer);
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        request
            .body(match body {
                Some(body) => Body::from(body.to_string()),
                None => Body::empty(),
            })
            .unwrap()
    };
    let answer = |response: Response| async move {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, body)
    };

    // Anonymous callers are refused with 401, like every `OperatorSession` route.
    for method in ["GET", "POST", "DELETE"] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri("/workspace/mesh")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} anonymous: location={:?}",
            response.headers().get("location")
        );
    }

    // RED: without the route this is a 404, not a record.
    let response = router
        .clone()
        .oneshot(call(
            "POST",
            admin.clone(),
            Some(json!({"broker": "https://broker.example.test:8443", "pins": [pin.clone()]})),
        ))
        .await
        .unwrap();
    let (status, body) = answer(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["configured"], json!(true));
    assert_eq!(body["broker"], json!("https://broker.example.test:8443"));
    assert_eq!(body["pins"], json!([pin]));

    let (status, body) = answer(
        router
            .clone()
            .oneshot(call("GET", admin.clone(), None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["pins"], json!([pin]), "the record reads back");

    // The audit names the broker origin and the pin count, never the pin.
    let row = console
        .inner
        .audit
        .newest(1)
        .await
        .into_iter()
        .next()
        .expect("one audit row");
    assert_eq!(row["kind"], "workspace.mesh");
    let detail = row["detail"].as_str().expect("a detail");
    assert!(
        detail.contains("https://broker.example.test:8443"),
        "{detail}"
    );
    assert!(detail.contains("pins=1"), "{detail}");
    assert!(
        !detail.contains(&pin),
        "the pin never enters the audit: {detail}"
    );

    // A member reads but cannot write; an admin of another workspace is refused the same way.
    let member = session_bearer_as(&console, Role::Member, console.inner.workspace_id()).await;
    let (status, body) = answer(
        router
            .clone()
            .oneshot(call("GET", member.clone(), None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a member may read: {body}");
    let (status, body) = answer(
        router
            .clone()
            .oneshot(call(
                "POST",
                member,
                Some(json!({"broker": "http://127.0.0.1:8080", "pins": []})),
            ))
            .await
            .unwrap(),
    )
    .await;
    let member_for_delete =
        session_bearer_as(&console, Role::Member, console.inner.workspace_id()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("workspace_policy_denied"));
    // A member's delete is refused by the same guard (the extractor resolves the session to
    // this workspace, so the role is the half a route test can present).
    let (status, body) = answer(
        router
            .clone()
            .oneshot(call("DELETE", member_for_delete, None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("workspace_policy_denied"));

    // Validation is the mesh's one broker policy, applied to the record.
    for body in [
        json!({"broker": "https://broker.example.test:8443", "pins": []}),
        json!({"broker": "http://203.0.113.7:8080", "pins": []}),
        json!({"broker": "http://127.0.0.1:8080", "pins": [pin.clone()]}),
        json!({"broker": "https://broker.example.test:8443", "pins": ["zz"]}),
        json!({"broker": "https://broker.example.test:8443", "pins": [pin.clone(), pin.clone()]}),
    ] {
        let (status, refused) = answer(
            router
                .clone()
                .oneshot(call("POST", admin.clone(), Some(body.clone())))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} -> {refused}");
    }

    let (status, body) = answer(router.oneshot(call("DELETE", admin, None)).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["configured"], json!(false));
    assert_eq!(body["pins"], json!([]));
}

/// A registration into a workspace with a record delivers it; without one the member is
/// absent, never null.
#[tokio::test]
async fn the_registration_answer_carries_the_workspace_mesh_record_when_set() {
    let console = real_console();
    let router = console.router();
    let answer = register_a_device(&console, router.clone(), 9).await;
    assert!(
        answer.get("mesh").is_none(),
        "an unset record is absent, not null: {answer}"
    );

    // The admin writes the record through the route under test, then a second device
    // registers: the answer is the workspace's record, not a per-device fact.
    let pin = summrise_mesh::Identity::generate().public_hex();
    let admin = session_bearer(&console).await;
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/workspace/mesh")
                .header("authorization", admin)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"broker": "https://broker.example.test:8443", "pins": [pin.clone()]})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the record is written before it can be delivered"
    );
    let answer = register_a_device(&console, router, 10).await;
    assert_eq!(
        answer["mesh"],
        json!({"broker": "https://broker.example.test:8443", "pins": [pin]}),
        "the workspace record is delivered"
    );
}

/// The rotation drill: a real TLS broker is restarted on the same origin with its next
/// identity, and the pin set - not the broker's identity - decides who still connects.
#[tokio::test]
async fn a_two_pin_trust_carries_a_client_across_a_broker_identity_swap() {
    use summrise_mesh::{Broker, BrokerTrust, Identity, Rendezvous, RendezvousError};

    let current = Identity::generate();
    let next = Identity::generate();
    let (current_pin, next_pin) = (current.public_bytes(), next.public_bytes());
    let peer = Identity::generate();
    let dial = |trust: BrokerTrust| {
        Rendezvous::new(peer.clone(), Vec::new(), 30_000)
            .with_timeout(std::time::Duration::from_secs(5))
            .with_broker_trust(trust)
    };

    // 1. The broker serves its current identity on a loopback origin.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    let broker_url = format!("https://{address}");
    let serving = tokio::spawn(async move {
        Broker::new()
            .serve_tls(listener, current)
            .await
            .expect("the drill broker serves")
    });
    dial(BrokerTrust::pinned(vec![current_pin]))
        .register(&broker_url)
        .await
        .expect("the current identity is trusted");

    // 2. The identity swaps: the same origin now presents the next key.
    serving.abort();
    let _ = serving.await;
    let mut rebound = None;
    for _ in 0..50 {
        match tokio::net::TcpListener::bind(address).await {
            Ok(listener) => {
                rebound = Some(listener);
                break;
            }
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
        }
    }
    let listener = rebound.expect("the origin is bindable again after the swap");
    tokio::spawn(async move {
        Broker::new()
            .serve_tls(listener, next)
            .await
            .expect("the drill broker serves")
    });

    // 3. A client that trusted [old, next] still connects; the old pin alone now refuses,
    //    and the new pin alone connects.
    dial(BrokerTrust::pinned(vec![current_pin, next_pin]))
        .register(&broker_url)
        .await
        .expect("the rotation pin carries the client across the swap");
    assert!(
        matches!(
            dial(BrokerTrust::pinned(vec![current_pin]))
                .register(&broker_url)
                .await,
            Err(RendezvousError::PinMismatch)
        ),
        "the old pin alone refuses the new identity"
    );
    dial(BrokerTrust::pinned(vec![next_pin]))
        .register(&broker_url)
        .await
        .expect("the new identity is trusted on its own");
}

/// `GET /mesh` reports the trust this console would dial with: the pins are public keys, so
/// naming them is safe, and `pinned` is what tells an operator a TLS broker is configured.
#[tokio::test]
async fn the_mesh_status_reports_the_pins_it_trusts() {
    let mut console = real_console();
    let pin = summrise_mesh::Identity::generate().public_hex();
    {
        let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
        // A loopback endpoint nothing listens on: the probe fails fast, and the test is about
        // what the view reports, not about a live broker.
        inner.mesh_broker = Some("https://127.0.0.1:1".to_owned());
        inner.mesh_broker_trust = summrise_mesh::BrokerTrust::from_hex(Some(&pin), None, false)
            .expect("the pin is a public key");
    }
    let router = console.router();
    let operator = session_bearer(&console).await;
    let response = router
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/mesh")
                .header("authorization", operator)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(answer["configured"], json!(true));
    assert_eq!(answer["broker"], json!("https://127.0.0.1:1"));
    assert_eq!(answer["pinned"], json!(true));
    assert_eq!(answer["pins"], json!([pin]));
}
