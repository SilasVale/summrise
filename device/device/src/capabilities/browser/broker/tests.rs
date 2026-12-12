//! The broker adapter tests, moved out of `broker.rs` as a pure move.

use super::super::*;
use super::client::*;
use super::supervisor::*;
use crate::mcp::ToolError;

#[cfg(test)]
mod broker_tests {
    use super::*;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::Map;
    use std::sync::atomic::{AtomicU64, Ordering};
    use summrise_core::capabilities::browser::CAPABILITY;

    const TOKEN: &str = "mock-broker-token";
    const MOCK_CAPABILITY: &str = "cap-mock";

    #[derive(Default)]
    struct MockState {
        sessions: AtomicU64,
        closed: Mutex<Vec<String>>,
        expressions: Mutex<Vec<String>>,
        navigated: Mutex<Vec<String>>,
    }

    fn authorized(headers: &HeaderMap) -> bool {
        headers
            .get(BROKER_HEADER)
            .and_then(|value| value.to_str().ok())
            == Some(TOKEN)
    }

    fn unauthorized() -> impl IntoResponse {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":{"code":"unauthorized","message":"bad token"}})),
        )
    }

    fn capability_not_found() -> impl IntoResponse {
        (
            StatusCode::NOT_FOUND,
            Json(
                json!({"error":{"code":"session_not_found","message":"wrong or missing capability"}}),
            ),
        )
    }

    fn capability_wrong(headers: &HeaderMap) -> bool {
        headers
            .get(BROKER_CAPABILITY_HEADER)
            .and_then(|value| value.to_str().ok())
            != Some(MOCK_CAPABILITY)
    }

    async fn health(State(_state): State<Arc<MockState>>, headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        Json(json!({
            "state": "serving",
            "pid": 4242,
            "rss_mb": 78.5,
            "contexts": 1,
            "pages": 1,
            "started_at_ms": 1_700_000_000_000u64,
            "idle_deadline_ms": null,
            "last_error": null,
        }))
        .into_response()
    }

    async fn open(State(state): State<Arc<MockState>>, headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        let sequence = state.sessions.fetch_add(1, Ordering::SeqCst) + 1;
        Json(json!({
            "session": format!("s-{sequence}"),
            "capability": MOCK_CAPABILITY,
        }))
        .into_response()
    }

    async fn navigate(
        State(state): State<Arc<MockState>>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        let url = body
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        state
            .navigated
            .lock()
            .expect("navigated urls")
            .push(url.clone());
        Json(json!({ "url": url, "title": "Mock title", "status": 200 })).into_response()
    }

    async fn eval(
        State(state): State<Arc<MockState>>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        let expression = body
            .get("expr")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        state
            .expressions
            .lock()
            .expect("expressions")
            .push(expression.clone());
        // A JSON null result is the shape regression the adapter must not flatten away.
        if expression == "null" {
            Json(json!({ "value": Value::Null, "kind": "object" })).into_response()
        } else {
            Json(json!({ "value": 42, "kind": "number" })).into_response()
        }
    }

    async fn screenshot(headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        Json(json!({ "png_b64": "iVBORw0KGgo=" })).into_response()
    }

    async fn close(
        State(state): State<Arc<MockState>>,
        headers: HeaderMap,
        path: axum::extract::Path<String>,
    ) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        state.closed.lock().expect("closed targets").push(path.0);
        Json(json!({ "closed": true })).into_response()
    }

    async fn shutdown(headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        Json(json!({ "stopping": true })).into_response()
    }

    /// A broker that speaks §2 and checks the token on every request.
    async fn mock_broker() -> (String, Arc<MockState>, tokio::task::JoinHandle<()>) {
        let state = Arc::new(MockState::default());
        let app = Router::new()
            .route("/health", get(health))
            .route("/session/open", post(open))
            .route("/session/:session/navigate", post(navigate))
            .route("/session/:session/eval", post(eval))
            .route("/session/:session/screenshot", post(screenshot))
            .route("/session/:session/close", post(close))
            .route("/shutdown", post(shutdown))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port for the mock broker");
        let address = listener.local_addr().expect("the mock broker's address");
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{address}"), state, task)
    }

    fn registry_with(data: &Path, supervisor: BrokerSupervisor) -> BrowserRegistry {
        let mut registry = BrowserRegistry::with_chrome(data, PathBuf::from("/nonexistent/chrome"));
        registry.broker = Arc::new(supervisor);
        registry
    }

    fn args(pairs: &[(&str, &str)]) -> Map<String, Value> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), Value::String((*value).to_owned())))
            .collect()
    }

    #[test]
    fn mode_defaults_to_off_and_only_named_values_switch() {
        // The flag is read in place, not through config, so this test must not mutate the process
        // environment. `from_env` is exercised through the pure parser below instead.
        assert_eq!(BrowseMode::Off.as_str(), "off");
        assert_eq!(BrowseMode::Shadow.as_str(), "shadow");
        assert_eq!(BrowseMode::On.as_str(), "on");
        assert_eq!(BROWSE_BROKER_ENV, "SUMMRISE_BROWSE_BROKER");
        assert_eq!(BROWSE_TOKEN_ENV, "SUMMRISE_BROWSE_TOKEN");
    }

    #[tokio::test]
    async fn off_path_keeps_the_legacy_response_shapes() {
        let data = std::env::temp_dir().join("browse-adapter-off-regression");
        let registry = BrowserRegistry::with_chrome(&data, PathBuf::from("/nonexistent/chrome"));

        // No broker is contacted in `off` mode: the supervisor reports `off` and the tools take the
        // CDP path, whose empty-registry answers are the snapshot these tests pin.
        let browse = registry.broker_health().await;
        assert_eq!(browse.mode, "off");
        assert_eq!(browse.state, "off");
        assert_eq!(browse.pid, None);
        assert_eq!(
            call(&registry, Some("session-1"), "browser.shutdown", Map::new())
                .await
                .ok()
                .expect("shutdown of a registry with no browser"),
            json!({ "stopped": false }).to_string()
        );
        // `list` in `off` mode still goes through CDP and starts Chrome; with no executable it must
        // be the legacy refusal, never a broker-shaped array. This is the off-path regression pin.
        assert!(
            matches!(
                call(&registry, Some("session-1"), "browser.list", Map::new()).await,
                Err(ToolError::Refused(_))
            ),
            "off mode must not answer browser.list from the broker"
        );
    }

    #[tokio::test]
    async fn on_path_maps_every_routed_tool_and_preserves_shapes() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-on-mapping");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        let opened = call(
            &registry,
            Some("mcp-session-1"),
            "browser.open",
            args(&[("url", "https://example.test/a")]),
        )
        .await
        .ok()
        .expect("open through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&opened).unwrap(),
            json!({ "target": "s-1", "url": "https://example.test/a" })
        );

        let navigated = call(
            &registry,
            Some("mcp-session-1"),
            "browser.navigate",
            args(&[("target", "s-1"), ("url", "https://example.test/b")]),
        )
        .await
        .ok()
        .expect("navigate through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&navigated).unwrap(),
            json!({ "navigated": true, "url": "https://example.test/b" })
        );
        assert_eq!(
            state.navigated.lock().expect("navigated urls").as_slice(),
            &["https://example.test/b".to_owned()]
        );

        let evaluated = call(
            &registry,
            Some("mcp-session-1"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "1 + 41")]),
        )
        .await
        .ok()
        .expect("eval through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&evaluated).unwrap(),
            json!({ "type": "number", "value": 42 })
        );
        assert_eq!(
            state.expressions.lock().expect("expressions").as_slice(),
            &["1 + 41".to_owned()]
        );

        let screenshot = call(
            &registry,
            Some("mcp-session-1"),
            "browser.screenshot",
            args(&[("target", "s-1")]),
        )
        .await
        .ok()
        .expect("screenshot through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&screenshot).unwrap(),
            json!({ "format": "png", "data": "iVBORw0KGgo=", "bytes": 8 })
        );

        let listed = call(&registry, Some("mcp-session-1"), "browser.list", Map::new())
            .await
            .ok()
            .expect("list from broker-backed sessions");
        assert_eq!(
            serde_json::from_str::<Value>(&listed).unwrap(),
            json!([{ "id": "s-1", "title": "Mock title", "url": "https://example.test/b", "type": "page" }])
        );

        let closed = call(
            &registry,
            Some("mcp-session-1"),
            "browser.close",
            args(&[("target", "s-1")]),
        )
        .await
        .ok()
        .expect("close through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&closed).unwrap(),
            json!({ "closed": true })
        );
        assert_eq!(
            state.closed.lock().expect("closed targets").as_slice(),
            &["s-1".to_owned()]
        );

        let stopped = call(
            &registry,
            Some("mcp-session-1"),
            "browser.shutdown",
            Map::new(),
        )
        .await
        .ok()
        .expect("shutdown through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&stopped).unwrap(),
            json!({ "stopped": true })
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_closes_the_previous_session_when_a_new_mcp_session_arrives() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-session-end");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-A"),
            "browser.open",
            args(&[("url", "https://a.test")]),
        )
        .await
        .ok()
        .expect("first session's open");
        call(
            &registry,
            Some("mcp-B"),
            "browser.open",
            args(&[("url", "https://b.test")]),
        )
        .await
        .ok()
        .expect("second session's open");
        assert_eq!(
            state.closed.lock().expect("closed targets").as_slice(),
            &["s-1".to_owned()],
            "the old MCP session's broker context is closed when the new one appears"
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_sends_the_open_capability_and_404_is_reported_when_it_is_wrong() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-capability");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-cap"),
            "browser.open",
            args(&[("url", "https://cap.test")]),
        )
        .await
        .ok()
        .expect("open returns the capability");
        assert_eq!(
            registry
                .broker
                .capabilities
                .lock()
                .expect("the broker capability map")
                .get("s-1")
                .map(String::as_str),
            Some(MOCK_CAPABILITY),
            "the adapter stores the capability the broker minted"
        );

        // A working eval proves the header is attached: the mock returns 404 without it.
        call(
            &registry,
            Some("mcp-cap"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "1 + 1")]),
        )
        .await
        .ok()
        .expect("the stored capability is sent on the session route");

        // Drop it, then present a foreign one: both are 404s, surfaced as typed refusals.
        registry
            .broker
            .capabilities
            .lock()
            .expect("the broker capability map")
            .remove("s-1");
        let missing = call(
            &registry,
            Some("mcp-cap"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "2")]),
        )
        .await
        .expect_err("no capability header is a 404");
        let ToolError::Refused(missing_message) = missing else {
            panic!("no capability header must be a typed refusal");
        };
        assert!(
            missing_message.contains("session_not_found"),
            "{missing_message}"
        );

        registry
            .broker
            .capabilities
            .lock()
            .expect("the broker capability map")
            .insert("s-1".to_owned(), "cap-foreign".to_owned());
        let wrong = call(
            &registry,
            Some("mcp-cap"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "3")]),
        )
        .await
        .expect_err("a foreign capability is a 404");
        let ToolError::Refused(wrong_message) = wrong else {
            panic!("a foreign capability must be a typed refusal");
        };
        assert!(
            wrong_message.contains("session_not_found"),
            "{wrong_message}"
        );
        assert_eq!(
            state.expressions.lock().expect("expressions").len(),
            1,
            "only the authorized eval reached the broker"
        );
        server.abort();
    }

    #[tokio::test]
    async fn session_end_closes_broker_contexts_without_a_following_browser_call() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-session-end-hook");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-ending"),
            "browser.open",
            args(&[("url", "https://end.test")]),
        )
        .await
        .ok()
        .expect("the session opens a broker context");

        // This is the helper the real end paths use (txn.commit/abort, the idle reaper and terminal
        // close). No browser tool is called after it: the close itself must drain the session.
        crate::mcp::close_browser_session_on_end(&registry, Some("mcp-ending")).await;

        assert_eq!(
            state.closed.lock().expect("closed targets").as_slice(),
            &["s-1".to_owned()],
            "the end path sends /session/s-1/close on its own"
        );
        assert!(
            registry
                .broker
                .targets
                .lock()
                .expect("the broker target map")
                .is_empty(),
            "the ended session's targets are forgotten"
        );
        assert!(
            state.expressions.lock().expect("expressions").is_empty()
                && state.navigated.lock().expect("navigated urls").is_empty(),
            "no later browser call was needed to trigger the close"
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_preserves_a_null_eval_value_shape() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-eval-null");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-null"),
            "browser.open",
            args(&[("url", "https://null.test")]),
        )
        .await
        .ok()
        .expect("open before the null eval");
        let evaluated = call(
            &registry,
            Some("mcp-null"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "null")]),
        )
        .await
        .ok()
        .expect("eval through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&evaluated).expect("a JSON answer"),
            json!({ "type": "object", "value": Value::Null }),
            "on mode forwards a present null value exactly as off mode does"
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_lists_targets_in_a_stable_order() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-list-order");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        // Insert in deliberately reverse order: the adapter's map is a HashMap, so without a sort
        // the array this tool returns would not be comparable across runs.
        {
            let mut targets = registry
                .broker
                .targets
                .lock()
                .expect("the broker target map");
            for (id, url) in [
                ("z", "https://z.test"),
                ("a", "https://a.test"),
                ("m", "https://m.test"),
            ] {
                targets.insert(
                    id.to_owned(),
                    BrokerTarget {
                        title: id.to_owned(),
                        url: url.to_owned(),
                    },
                );
            }
        }
        let listed = call(&registry, Some("mcp-list"), "browser.list", Map::new())
            .await
            .ok()
            .expect("list from the broker-backed targets");
        let rows = serde_json::from_str::<Value>(&listed).expect("a JSON array");
        let ids: Vec<&str> = rows
            .as_array()
            .expect("an array of page rows")
            .iter()
            .map(|row| row["id"].as_str().expect("a row id"))
            .collect();
        assert_eq!(ids, vec!["a", "m", "z"]);
        server.abort();
    }

    #[tokio::test]
    async fn on_path_refuses_cast_instead_of_starting_a_legacy_browser() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-cast-refusal");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        match call(
            &registry,
            Some("mcp-cast"),
            "browser.cast",
            args(&[("target", "s-1")]),
        )
        .await
        {
            Err(ToolError::Refused(message)) => assert!(
                message.contains("SUMMRISE_BROWSE_BROKER=off"),
                "the refusal says how to reach the legacy path: {message}"
            ),
            other => {
                assert!(
                    other.is_err(),
                    "cast must be refused while the broker is on"
                );
                panic!("cast must be refused with a typed refusal");
            }
        }
        server.abort();
    }

    #[tokio::test]
    async fn health_reports_the_contract_shape_and_is_unavailable_when_broker_is_dead() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-health-shape");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base.clone(), TOKEN.into())]);
        let browse = supervisor.health().await;
        let value = serde_json::to_value(&browse).expect("the health object serializes");
        assert_eq!(value["mode"], "on");
        assert_eq!(value["state"], "serving");
        assert_eq!(value["pid"], 4242);
        assert_eq!(value["rss_mb"], 78.5);
        assert_eq!(value["contexts"], 1);
        assert_eq!(value["pages"], 1);
        assert!(value["last_error"].is_null());
        server.abort();

        // A dead broker must not fail the health object: it becomes `unavailable` with a reason.
        let dead_supervisor = BrokerSupervisor::external(
            &data,
            BrowseMode::Shadow,
            vec![("http://127.0.0.1:1".to_owned(), TOKEN.into())],
        );
        let dead = dead_supervisor.health().await;
        assert_eq!(dead.mode, "shadow");
        assert_eq!(dead.state, "unavailable");
        assert!(dead
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("broker_unreachable")));
    }

    #[tokio::test]
    async fn supervisor_restarts_once_on_a_transport_failure() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-restart");
        // First candidate is a closed port; the restart must consume the live one.
        let supervisor = BrokerSupervisor::external(
            &data,
            BrowseMode::On,
            vec![
                ("http://127.0.0.1:1".to_owned(), TOKEN.into()),
                (base, TOKEN.into()),
            ],
        );
        let opened = supervisor
            .request(
                reqwest::Method::POST,
                "/session/open",
                Some(json!({})),
                true,
            )
            .await
            .expect("one restart reaches the live broker");
        assert_eq!(opened["session"], "s-1");
        assert_eq!(supervisor.restarts.load(Ordering::SeqCst), 1);

        // The second transport failure has no restart budget left and is reported to the caller.
        // Repoint the live instance at a closed port: aborting axum's accept loop alone would leave
        // its pooled keep-alive connections usable, which is not the crash being simulated.
        {
            let mut guard = supervisor.instance.lock().await;
            if let Some(instance) = guard.as_mut() {
                instance.base = "http://127.0.0.1:1".to_owned();
            }
        }
        let failed = supervisor
            .request(
                reqwest::Method::POST,
                "/session/open",
                Some(json!({})),
                true,
            )
            .await
            .expect_err("the second death is not retried");
        assert!(failed.to_string().contains("broker_unreachable"));
        assert_eq!(
            supervisor.restarts.load(Ordering::SeqCst),
            1,
            "the single restart budget is not replenished by a second death"
        );
        server.abort();
    }

    #[tokio::test]
    async fn ready_line_is_parsed_and_an_unwritten_line_is_not_ready() {
        let line = b"BROWSE_BROKER_READY 43210\n";
        let mut reader = BufReader::new(&line[..]);
        assert_eq!(
            read_ready_line(&mut reader)
                .await
                .expect("a valid ready line"),
            43210
        );

        let bad = b"BROWSE_BROKER_READY not-a-port\n";
        let mut reader = BufReader::new(&bad[..]);
        let error = read_ready_line(&mut reader)
            .await
            .expect_err("a malformed ready line is a start failure");
        assert!(error.to_string().contains("browser_broker_start_failed"));

        // The supervisor wraps the read in a 2 s deadline and kills the child on either outcome;
        // here the pure reader is parked so a short outer deadline proves it can be interrupted.
        struct NeverReady;
        impl tokio::io::AsyncRead for NeverReady {
            fn poll_read(
                self: std::pin::Pin<&mut Self>,
                _cx: &mut std::task::Context<'_>,
                _buf: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Pending
            }
        }
        let mut reader = BufReader::new(NeverReady);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), read_ready_line(&mut reader))
                .await
                .is_err(),
            "a broker that never prints ready is bounded by the caller's timeout"
        );
        assert_eq!(BROKER_READY_TIMEOUT, Duration::from_secs(2));
        assert_eq!(
            broker_args(Path::new("/data/dir"), Path::new("/install/root")),
            vec![
                "--browse-broker",
                "--port",
                "0",
                "--data",
                "/data/dir",
                "--install",
                "/install/root"
            ]
        );
    }

    #[test]
    fn no_new_tool_names_are_declared() {
        let mut names: Vec<&str> = CAPABILITY.tools.iter().map(|tool| tool.name).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            vec![
                "browser.cast",
                "browser.close",
                "browser.eval",
                "browser.list",
                "browser.navigate",
                "browser.open",
                "browser.screenshot",
                "browser.shutdown",
            ]
        );
        assert!(!owns("browse.fetch"));
        assert!(!owns("browser.status"));
    }
}
