//! Mock broker and registry fixtures, moved out of `broker::tests` as a pure move.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::Map;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

pub(super) const TOKEN: &str = "mock-broker-token";
pub(super) const MOCK_CAPABILITY: &str = "cap-mock";

#[derive(Default)]
pub(super) struct MockState {
    pub(super) sessions: AtomicU64,
    pub(super) closed: Mutex<Vec<String>>,
    pub(super) expressions: Mutex<Vec<String>>,
    pub(super) navigated: Mutex<Vec<String>>,
}

pub(super) fn authorized(headers: &HeaderMap) -> bool {
    headers
        .get(BROKER_HEADER)
        .and_then(|value| value.to_str().ok())
        == Some(TOKEN)
}

pub(super) fn unauthorized() -> impl IntoResponse {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error":{"code":"unauthorized","message":"bad token"}})),
    )
}

pub(super) fn capability_not_found() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"error":{"code":"session_not_found","message":"wrong or missing capability"}})),
    )
}

pub(super) fn capability_wrong(headers: &HeaderMap) -> bool {
    headers
        .get(BROKER_CAPABILITY_HEADER)
        .and_then(|value| value.to_str().ok())
        != Some(MOCK_CAPABILITY)
}

pub(super) async fn health(
    State(_state): State<Arc<MockState>>,
    headers: HeaderMap,
) -> impl IntoResponse {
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

pub(super) async fn open(
    State(state): State<Arc<MockState>>,
    headers: HeaderMap,
) -> impl IntoResponse {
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

pub(super) async fn navigate(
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

pub(super) async fn eval(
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

pub(super) async fn screenshot(headers: HeaderMap) -> impl IntoResponse {
    if !authorized(&headers) {
        return unauthorized().into_response();
    }
    if capability_wrong(&headers) {
        return capability_not_found().into_response();
    }
    Json(json!({ "png_b64": "iVBORw0KGgo=" })).into_response()
}

pub(super) async fn close(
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

pub(super) async fn shutdown(headers: HeaderMap) -> impl IntoResponse {
    if !authorized(&headers) {
        return unauthorized().into_response();
    }
    Json(json!({ "stopping": true })).into_response()
}

/// A broker that speaks §2 and checks the token on every request.
pub(super) async fn mock_broker() -> (String, Arc<MockState>, tokio::task::JoinHandle<()>) {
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

pub(super) fn registry_with(data: &Path, supervisor: BrokerSupervisor) -> BrowserRegistry {
    let mut registry = BrowserRegistry::with_chrome(data, PathBuf::from("/nonexistent/chrome"));
    registry.broker = Arc::new(supervisor);
    registry
}

pub(super) fn args(pairs: &[(&str, &str)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), Value::String((*value).to_owned())))
        .collect()
}
