//! The router leg: the console answer becomes the route the dialer reads.

use super::*;

// -------------------------------------------------------------------------------------------
// The router leg: the console's answer becomes the route the dialer reads.
// -------------------------------------------------------------------------------------------

/// One recorded console request: the bearer it saw and the JSON body.
type Seen = Arc<Mutex<Vec<(Option<String>, Value)>>>;

/// A console peer door on loopback answering `answer`, recording every request.
async fn console_door(answer: (u16, Value)) -> (String, Seen) {
    use axum::extract::State;
    use axum::http::HeaderMap;

    async fn resolve(
        State((seen, answer)): State<(Seen, (u16, Value))>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let bearer = headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        seen.lock()
            .expect("the request record")
            .push((bearer, request));
        let status = StatusCode::from_u16(answer.0).expect("a status");
        (status, Json(answer.1.clone())).into_response()
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the door's address");
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let state = (seen.clone(), answer);
    tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/peer/resolve", post(resolve))
                .with_state(state),
        )
        .await
        .expect("the console door serves");
    });
    (format!("http://{address}"), seen)
}

/// The console origin a channel URL names, with the HTTP scheme a request needs.
#[test]
fn the_console_origin_is_the_channel_origin_with_an_http_scheme() {
    assert_eq!(
        http_origin("wss://work.example/").as_deref(),
        Some("https://work.example")
    );
    assert_eq!(
        http_origin("ws://127.0.0.1:7738").as_deref(),
        Some("http://127.0.0.1:7738")
    );
    assert_eq!(
        http_origin("https://work.example/prefix/").as_deref(),
        Some("https://work.example/prefix")
    );
    for bad in ["", "ftp://work.example", "work.example", "wss://"] {
        assert_eq!(http_origin(bad), None, "{bad:?} is not a console URL");
    }
}

/// **FLAG OFF IS THE TYPED `UNAVAILABLE`.** A resolved peer answer without a signed route is
/// the console saying it cannot mint one; the entry has nothing to dial and says so.
#[test]
fn a_console_answer_without_a_route_is_unavailable() {
    let answer = json!({ "resolution": "resolved", "device": target_peer() });
    assert_eq!(
        route_from_answer(200, &answer),
        Err(RouteRefusal::Unavailable)
    );
}

/// A refusal keeps its bare code: the door's policy refusal is `unknown`, everything else is
/// the router not being reachable.
#[test]
fn a_console_refusal_keeps_the_bare_code() {
    let refused = json!({ "error": "workspace_policy_denied" });
    assert_eq!(route_from_answer(403, &refused), Err(RouteRefusal::Unknown));
    assert_eq!(
        route_from_answer(503, &json!({ "error": "unavailable" })),
        Err(RouteRefusal::Unavailable)
    );
}

/// A route this build cannot read whole is no route: never a partial grant.
#[test]
fn a_malformed_route_is_unavailable() {
    let answer = json!({ "route": { "route_grant": { "v": 2 }, "signature": "00" } });
    assert_eq!(
        route_from_answer(200, &answer),
        Err(RouteRefusal::Unavailable)
    );
}

/// **THE CONSOLE'S SIGNED ROUTE IS THE ROUTE THE DIALER READS.** One POST, the service the call
/// names and this node's own bearer - never the browser's credential or workspace.
#[tokio::test]
async fn a_console_answer_with_a_signed_grant_is_consumed_as_a_route() {
    let grant = route_to(&target_peer());
    let (origin, seen) = console_door((
        200,
        json!({
            "resolution": "resolved",
            "device": target_peer(),
            "route": serde_json::to_value(&grant).expect("a wire shape"),
        }),
    ))
    .await;
    let routes = ConsoleRoute {
        origin,
        token: "srm_test".to_owned(),
        client: reqwest::Client::new(),
    };
    let service = ServiceName::parse("state.get").expect("a service name");
    let credential = credential_for(&target_peer(), &call_request(1));

    let route = routes
        .route(RouteRequest {
            credential: &credential,
            service: &service,
            workspace: &workspace(),
        })
        .await
        .expect("a signed route");
    assert_eq!(route.route_grant.target, target_peer());
    assert_eq!(route.signature, grant.signature);

    let seen = seen.lock().expect("the request record");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0.as_deref(), Some("Bearer srm_test"));
    assert_eq!(seen[0].1, json!({ "service": "state.get" }));
    let body = seen[0].1.to_string();
    assert!(
        !body.contains(&workspace()),
        "the browser's workspace never leaves the entry: {body}"
    );
    assert!(
        !body.contains("proof"),
        "the browser's credential never leaves the entry: {body}"
    );
}
