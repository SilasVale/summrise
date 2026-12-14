//! HTTP surface: the loopback router, its token middleware, and the request handlers.
//!
//! Extracted from `broker.rs`; the parent imports `router`, so the served paths and the
//! handler behavior are unchanged.

use super::*;

pub(super) fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/read", post(read))
        .route("/session/open", post(session_open))
        .route("/session/:sid/navigate", post(session_navigate))
        .route("/session/:sid/snapshot", post(session_snapshot))
        .route("/session/:sid/click", post(session_click))
        .route("/session/:sid/type", post(session_type))
        .route("/session/:sid/eval", post(session_eval))
        .route("/session/:sid/screenshot", post(session_screenshot))
        .route("/session/:sid/close", post(session_close))
        .route("/shutdown", post(shutdown))
        .layer(middleware::from_fn_with_state(state.clone(), authenticate))
        .with_state(state)
}

/// The per-boot token is the only authority on this socket. A constant-shape comparison keeps the
/// header check from becoming an oracle for the token's prefix.
async fn authenticate(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let matches = secret_eq(
        request
            .headers()
            .get(TOKEN_HEADER)
            .and_then(|value| value.to_str().ok()),
        &state.token,
    );
    if !matches {
        return ApiError::unauthorized().into_response();
    }
    next.run(request).await
}

async fn health(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let inner = state.inner.lock().await;
    Ok(Json(json!({
        "state": inner.lifecycle.as_str(),
        "pid": std::process::id(),
        "rss_mb": rss_mb(),
        "contexts": inner.sessions.len(),
        "pages": inner.sessions.iter().map(|session| session.pages).sum::<usize>(),
        "started_at_ms": inner.started_at_ms,
        "idle_deadline_ms": inner.idle_deadline.map(instant_ms).unwrap_or(0),
        // Health is reachable without a caller identity at the HTTP layer; never echo raw CDP text.
        "last_error": scrub_value(&inner.last_error.clone().unwrap_or(Value::Null)),
    })))
}

async fn read(
    State(state): State<AppState>,
    Json(request): Json<ReadRequest>,
) -> ApiResult<Json<Value>> {
    validate_url(&request.url)?;
    let timeout = request_timeout(request.timeout_ms);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = read_once(&mut inner, &request, timeout).await;
    inner.release();
    result
}

async fn session_open(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = open_session(&mut inner, caller.owner.as_deref()).await;
    inner.release();
    result
}

async fn session_navigate(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
    Json(request): Json<NavigateRequest>,
) -> ApiResult<Json<Value>> {
    validate_url(&request.url)?;
    let timeout = request_timeout(request.timeout_ms);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = navigate_session(&mut inner, &sid, &caller, &request.url, timeout).await;
    inner.release();
    result
}

async fn session_snapshot(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = snapshot_session(&mut inner, &sid, &caller, timeout).await;
    inner.release();
    result
}

async fn session_click(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
    Json(request): Json<RefRequest>,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = click_session(&mut inner, &sid, &caller, &request.reference, timeout).await;
    inner.release();
    result
}

async fn session_type(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
    Json(request): Json<TypeRequest>,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = type_session(&mut inner, &sid, &caller, &request, timeout).await;
    inner.release();
    result
}

async fn session_eval(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
    Json(request): Json<EvalRequest>,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = eval_session(&mut inner, &sid, &caller, &request.expr, timeout).await;
    inner.release();
    result
}

async fn session_screenshot(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let timeout = request_timeout(None);
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    inner.acquire();
    let result = screenshot_session(&mut inner, &sid, &caller, timeout).await;
    inner.release();
    result
}

async fn session_close(
    State(state): State<AppState>,
    PathParam(sid): PathParam<String>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let caller = Caller::from_headers(&headers);
    let mut inner = state.inner.lock().await;
    let position = inner
        .sessions
        .iter()
        .position(|session| {
            session.id == sid
                && secret_eq(caller.capability.as_deref(), &session.capability)
                && (caller.owner.is_none()
                    || secret_eq(
                        caller.owner.as_deref(),
                        session.owner.as_deref().unwrap_or(""),
                    ))
        })
        .ok_or_else(|| ApiError::not_found("session_not_found", "no such session"))?;
    let session = inner
        .sessions
        .remove(position)
        .expect("the index was just found");
    if let Some(cdp) = inner.cdp.as_mut() {
        let _ = cdp
            .close_target(&session.target, Duration::from_secs(2))
            .await;
        let _ = cdp
            .dispose_context(&session.context, Duration::from_secs(2))
            .await;
    }
    inner.settle_idle();
    Ok(Json(json!({ "closed": true })))
}

async fn shutdown(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let _ = state.stopping.send(true);
    Ok(Json(json!({ "stopping": true })))
}
