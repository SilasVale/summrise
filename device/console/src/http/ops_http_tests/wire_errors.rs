//! The ops and wire error contract: every door's refusal body keeps one shape, and the
//! shape is asserted per door (ops, MCP, page, page API, journal/join queries).

use super::*;

/// Every ops door refuses a malformed input with one wire shape: a 400 JSON object carrying a
/// named `error`. The exact body is the contract per door — a plain refusal is only the name,
/// `invalid_range` is the one that echoes the bounds it rejected, and no serde detail leaks.
/// A present body is never silently read as an absent one.
#[tokio::test]
async fn ops_error_bodies_share_one_wire_contract() {
    let mut console = real_console();
    {
        let inner =
            Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
        // Local enables every stream door; the takeover policy grants the action it gates.
        inner.ops.mode = ops::OpsMode::Local;
        inner.ops_policy.takeover = true;
    }
    let router = console.router();
    let operator = session_bearer(&console).await;
    let request = |method: &str, uri: &str, payload: Option<&str>| {
        let builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", operator.clone());
        match payload {
            Some(payload) => builder
                .header("content-type", "application/json")
                .body(Body::from(payload.to_owned()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        }
    };

    for (method, uri, payload, expected) in [
        (
            "GET",
            "/ops/query?limit=abc",
            None,
            json!({ "error": "invalid_query" }),
        ),
        (
            "GET",
            "/ops/query?limit=-1",
            None,
            json!({ "error": "invalid_query" }),
        ),
        (
            "GET",
            "/ops/query?limit=1&limit=2",
            None,
            json!({ "error": "invalid_query" }),
        ),
        (
            "GET",
            "/ops/events?device=a&device=b",
            None,
            json!({ "error": "invalid_query" }),
        ),
        (
            "GET",
            "/ops/replay?from_seq=abc",
            None,
            json!({ "error": "invalid_query" }),
        ),
        (
            "GET",
            "/ops/replay?to_seq=-1",
            None,
            json!({ "error": "invalid_query" }),
        ),
        (
            "GET",
            "/ops/replay?limit=1.5",
            None,
            json!({ "error": "invalid_query" }),
        ),
        (
            "GET",
            "/ops/frames/pack?from_seq=abc",
            None,
            json!({ "error": "invalid_query" }),
        ),
        (
            "GET",
            "/ops/frames/pack?to_seq=-1",
            None,
            json!({ "error": "invalid_query" }),
        ),
        (
            "GET",
            "/ops/frames/pack?limit=1.5",
            None,
            json!({ "error": "invalid_query" }),
        ),
        (
            "GET",
            "/ops/replay?from_seq=3&to_seq=2",
            None,
            json!({ "error": "invalid_range", "from_seq": 3, "to_seq": 2 }),
        ),
        (
            "GET",
            "/ops/frames/pack?from_seq=3&to_seq=2",
            None,
            json!({ "error": "invalid_range", "from_seq": 3, "to_seq": 2 }),
        ),
        (
            "POST",
            "/ops/capability",
            Some("not-json"),
            json!({ "error": "invalid_body" }),
        ),
        (
            "POST",
            "/ops/heartbeat",
            Some("not-json"),
            json!({ "error": "invalid_body" }),
        ),
        (
            "POST",
            "/ops/takeover",
            Some("not-json"),
            json!({ "error": "invalid_body" }),
        ),
    ] {
        let response = router
            .clone()
            .oneshot(request(method, uri, payload))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{method} {uri}");
        assert_eq!(
            response
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok()),
            Some("application/json"),
            "{method} {uri}"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| panic!("{method} {uri}: a JSON refusal, not axum's plain text"));
        assert!(
            body["error"]
                .as_str()
                .is_some_and(|error| !error.is_empty()),
            "{method} {uri}: the refusal is named"
        );
        assert_eq!(body, expected, "{method} {uri}: the exact contract body");
    }
}

/// The refusals before any handler runs share one shape too: an unauthenticated ops call is
/// the bare `unauthorized`, and a signed-in operator without the server policy's grant is
/// refused by name and told exactly which grant is missing.
#[tokio::test]
async fn ops_refusal_bodies_share_one_wire_contract() {
    let mut console = real_console();
    Arc::get_mut(&mut console.inner)
        .expect("the test owns the only console handle")
        .ops
        .mode = ops::OpsMode::Relay;
    let router = console.router();
    let operator = session_bearer(&console).await;
    let request = |method: &str, uri: &str, auth: Option<HeaderValue>| {
        let builder = Request::builder().method(method).uri(uri);
        let builder = match auth {
            Some(auth) => builder.header("authorization", auth),
            None => builder,
        };
        builder.body(Body::empty()).unwrap()
    };
    let json_body = |response: Response| async move {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).expect("a refusal is JSON")
    };

    for (method, uri) in [
        ("GET", "/ops/query"),
        ("GET", "/ops/replay"),
        ("GET", "/ops/frames/pack"),
        ("POST", "/ops/heartbeat"),
    ] {
        let response = router
            .clone()
            .oneshot(request(method, uri, None))
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {uri}"
        );
        assert_eq!(
            json_body(response).await,
            json!({ "error": "unauthorized" }),
            "{method} {uri}"
        );
    }

    // Takeover is an action: the policy default grants no operator the takeover door, and the
    // refusal names the exact grant instead of a generic forbidden.
    let response = router
        .oneshot(request("POST", "/ops/takeover", Some(operator)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(response).await,
        json!({ "error": "capability_refused", "required": "ops:takeover" })
    );
}

/// The doors outside `/ops/*` keep their refusals on the wire too: the MCP transport names
/// its door and asks for a bearer, and the page's own doors keep their shapes (the legacy
/// stream is the bare JSON 401; a sign-in link the store does not accept is the page's
/// plain-text sentence, because it is a browser navigation).
#[tokio::test]
async fn mcp_and_page_door_refusals_keep_their_wire_shape() {
    let console = real_console();
    let router = console.router();
    let answer = |response: Response| async move {
        let status = response.status();
        let challenge = response.headers().get("www-authenticate").cloned();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (
            status,
            challenge,
            String::from_utf8(bytes.to_vec()).unwrap(),
        )
    };

    // No bearer at the MCP transport: 401, the door and the wanted credential in the
    // sentence, and the HTTP challenge beside it.
    let (status, challenge, text) = answer(
        router
            .clone()
            .oneshot(mcp_request("/mcp/all", None, Some(peer())))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(challenge.is_some(), "a bearer door carries its challenge");
    let body: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(body["error"], "unauthorized");
    let message = body["message"].as_str().expect("the refusal says why");
    assert!(message.contains("/mcp/all"), "{message}");
    assert!(message.contains("bearer token"), "{message}");

    // A body the transport cannot read is refused by name before auth or parsing.
    let (status, _, text) = answer(
        router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp/all")
                    .header("content-type", "text/plain")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({ "error": "unsupported_media_type" })
    );

    // A client that cannot accept JSON is refused by name too.
    let (status, _, text) = answer(
        router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp/all")
                    .header("content-type", "application/json")
                    .header("accept", "text/event-stream")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_ACCEPTABLE);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({ "error": "not_acceptable" })
    );

    // The page door's legacy stream is the bare JSON 401.
    let (status, _, text) = answer(
        router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({ "error": "unauthorized" })
    );

    // A sign-in link the store does not accept is the page's own sentence, not JSON.
    let (status, _, text) = answer(
        router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/next?code=not-a-code")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(text, "That sign-in link was not accepted.");

    // A cross-site fetch of that link is refused before the code is spent, as JSON.
    let (status, _, text) = answer(
        router
            .oneshot(
                Request::builder()
                    .uri("/next?code=not-a-code")
                    .header("sec-fetch-site", "cross-site")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({ "error": "csrf_origin_refused" })
    );
}

/// The page's own JSON APIs keep one refusal shape too: the operator gate's 401, the named
/// 400 of a bad audit window or limit, and the named 404 of a capture the store never held.
#[tokio::test]
async fn page_api_refusal_bodies_keep_their_wire_shape() {
    let console = real_console();
    let router = console.router();
    let operator = session_bearer(&console).await;
    let get = |uri: &str, auth: Option<HeaderValue>| {
        let builder = Request::builder().uri(uri);
        let builder = match auth {
            Some(auth) => builder.header("authorization", auth),
            None => builder,
        };
        builder.body(Body::empty()).unwrap()
    };
    let json_body = |response: Response| async move {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice::<Value>(&bytes).expect("a refusal is JSON"),
        )
    };

    // No session: the page API is behind the operator gate, and the refusal is the bare 401.
    for uri in ["/audit", "/audit/day", "/audit/source", "/denials"] {
        let (status, body) = json_body(router.clone().oneshot(get(uri, None)).await.unwrap()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        assert_eq!(body, json!({ "error": "unauthorized" }), "{uri}");
    }

    for (uri, expected) in [
        ("/audit?limit=abc", json!({ "error": "invalid_limit" })),
        ("/audit?from=1", json!({ "error": "invalid_range" })),
        ("/audit?from=abc&to=2", json!({ "error": "invalid_range" })),
        ("/audit?from=2&to=2", json!({ "error": "invalid_range" })),
        ("/audit/export", json!({ "error": "invalid_range" })),
        (
            "/audit/export?from=abc&to=2",
            json!({ "error": "invalid_range" }),
        ),
        (
            "/audit/export?from=2&to=1",
            json!({ "error": "invalid_range" }),
        ),
        ("/audit/export?from=2", json!({ "error": "invalid_range" })),
        (
            // A u64 instant chrono cannot represent is refused, never formatted as a wrong date.
            "/audit/export?from=0&to=9223372036854775807",
            json!({ "error": "invalid_range" }),
        ),
        ("/denials?limit=abc", json!({ "error": "invalid_limit" })),
    ] {
        let (status, body) = json_body(
            router
                .clone()
                .oneshot(get(uri, Some(operator.clone())))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(body, expected, "{uri}");
    }

    // A capture id in the path is a guess, not a credential: an unknown machine is a named
    // 404, never a bare one and never a 500.
    let (status, body) = json_body(
        router
            .oneshot(get("/activity/shot/not-a-device/1", Some(operator)))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "unknown_device");
    assert!(body["message"].as_str().unwrap().contains("no machine"));
}

/// The journal and join doors parse their own query strings, so a malformed value is a named
/// JSON 400 whose sentence names the knob, never axum's plain text and never a silent default.
#[tokio::test]
async fn journal_and_join_query_refusals_keep_their_wire_shape() {
    let console = real_console();
    let device = test_device_id();
    lock(&console.inner.devices)
        .register(&device, &device, None, &[3u8; 32], 1_000)
        .expect("the test device registers");
    let router = console.router();
    let operator = session_bearer(&console).await;
    let get = |uri: &str, auth: Option<HeaderValue>| {
        let builder = Request::builder().uri(uri);
        let builder = match auth {
            Some(auth) => builder.header("authorization", auth),
            None => builder,
        };
        builder.body(Body::empty()).unwrap()
    };
    let json_body = |response: Response| async move {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice::<Value>(&bytes).expect("a refusal is JSON"),
        )
    };

    // No session: the page API is behind the operator gate.
    let (status, body) = json_body(
        router
            .clone()
            .oneshot(get("/journal/read", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));

    for (uri, status, error, names) in [
        (
            "/journal/read".to_owned(),
            StatusCode::BAD_REQUEST,
            "device_required",
            "?device=",
        ),
        (
            "/journal/read?device=not-a-device".to_owned(),
            StatusCode::NOT_FOUND,
            "unknown_device",
            "Machines page",
        ),
        (
            format!("/journal/read?device={device}&limit=0"),
            StatusCode::BAD_REQUEST,
            "invalid_limit",
            "?limit=",
        ),
        (
            format!("/journal/read?device={device}&limit=abc"),
            StatusCode::BAD_REQUEST,
            "invalid_limit",
            "?limit=",
        ),
        (
            format!("/journal/read?device={device}&before=0"),
            StatusCode::BAD_REQUEST,
            "invalid_before",
            "?before=",
        ),
        (
            format!("/journal/day?device={device}"),
            StatusCode::BAD_REQUEST,
            "invalid_day_from",
            "?from=",
        ),
        (
            format!("/journal/day?device={device}&from=1"),
            StatusCode::BAD_REQUEST,
            "invalid_day_to",
            "?to=",
        ),
        (
            format!("/journal/day?device={device}&from=1&to=abc"),
            StatusCode::BAD_REQUEST,
            "invalid_day_to",
            "?to=",
        ),
        (
            format!("/audit/join?device={device}"),
            StatusCode::BAD_REQUEST,
            "invalid_traces",
            "?traces=",
        ),
        (
            format!("/audit/join?device={device}&traces=a,,b"),
            StatusCode::BAD_REQUEST,
            "invalid_traces",
            "empty entry",
        ),
    ] {
        let (actual_status, body) = json_body(
            router
                .clone()
                .oneshot(get(&uri, Some(operator.clone())))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(actual_status, status, "{uri}");
        assert_eq!(body["error"], error, "{uri}");
        let message = body["message"]
            .as_str()
            .unwrap_or_else(|| panic!("{uri}: the refusal carries its sentence"));
        assert!(message.contains(names), "{uri}: {message}");
        let mut keys: Vec<&str> = body
            .as_object()
            .expect("the refusal is an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["error", "message"], "{uri}");
    }
}
