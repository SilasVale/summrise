//! The panel's Browser controls: one tab listing plus open/navigate/close/stop/cast/screenshot.
//!
//! Every door shares the same gate as Terminal's ([`panel_browser_allowed`]): the listener is
//! loopback and the request needs this boot's panel token or a verified C1 principal. Targets are
//! scoped to an owning session; `machine` is the only unscoped spelling. The router in
//! [`crate::http`] mounts these handlers, and the shared session evidence check
//! ([`crate::http::panel_session_known`]) stays beside the other panel routes.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;

use crate::capabilities::browser;
use crate::http::{
    error_response, now_ms, page_api_binding, page_api_binding_body, panel_call_begin,
    panel_call_end, AppState,
};

use super::{panel_session_known, work_session_id};

#[derive(Deserialize)]
struct PanelBrowserOpen {
    url: Option<String>,
    session: Option<String>,
}

#[derive(Deserialize)]
struct PanelBrowserNavigate {
    target: Option<String>,
    url: Option<String>,
    session: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PanelBrowserTarget {
    target: Option<String>,
    session: Option<String>,
}

/// The Browser gate is deliberately identical to Terminal's: the listener is loopback, and a
/// request that reached this handler another way still needs this boot's panel token or a
/// verified C1 principal bound to this request.
fn panel_browser_allowed(
    app: &AppState,
    peer: SocketAddr,
    headers: &HeaderMap,
    request: &crate::principal::RequestBinding<'_>,
) -> bool {
    peer.ip().is_loopback() && app.panel_authorized_or_principal(headers, request)
}

fn panel_browser_value(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// A work id names a recorded device-scope transaction, never a terminal session. The spelling check
/// is only a namespace split — the id must still resolve through the registry or the audit to be
/// "known"; a plausible but unrecorded `work-<boot>-<n>` stays unknown.

fn panel_browser_scope<'a>(
    app: &AppState,
    value: Option<&'a str>,
) -> Result<Option<&'a str>, Box<Response>> {
    let Some(session) = panel_browser_value(value) else {
        return Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_session",
            None,
        )));
    };
    if session == "machine" {
        return Ok(None);
    }
    // A work id records whose browser/files calls they were; it is never a browser target's owner.
    if work_session_id(session).is_some() {
        return Err(Box::new(error_response(
            StatusCode::NOT_FOUND,
            "unknown_session",
            None,
        )));
    }
    if panel_session_known(app, session) {
        Ok(Some(session))
    } else {
        Err(Box::new(error_response(
            StatusCode::NOT_FOUND,
            "unknown_session",
            None,
        )))
    }
}

/// A target's explicit owner is Session evidence without a Terminal, working transaction, or audit
/// row. Keep the existing evidence check for every other target so its refusal semantics do not move.
fn panel_browser_scope_for_target<'a>(
    app: &AppState,
    value: Option<&'a str>,
    target: &str,
) -> Result<Option<&'a str>, Box<Response>> {
    let Some(session) = panel_browser_value(value) else {
        return Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_session",
            None,
        )));
    };
    if session == "machine" {
        return Ok(None);
    }
    if app.browser.target_owned_by(target, session) {
        Ok(Some(session))
    } else {
        panel_browser_scope(app, Some(session))
    }
}

async fn panel_browser_target(
    app: &AppState,
    target: &str,
    session: Option<&str>,
) -> Result<(), Box<Response>> {
    app.browser
        .validate_target_for_session(target, session)
        .await
        .map_err(|error| Box::new(panel_browser_error_response(error)))
}

fn panel_browser_error(error: browser::BrowserError) -> (StatusCode, &'static str, String) {
    let detail = error.to_string();
    match error {
        browser::BrowserError::UnknownTarget => (StatusCode::NOT_FOUND, "unknown_target", detail),
        browser::BrowserError::TargetSessionMismatch => {
            (StatusCode::FORBIDDEN, "target_session_mismatch", detail)
        }
        browser::BrowserError::Stopped => (StatusCode::CONFLICT, "browser_stopped", detail),
        _ => (StatusCode::BAD_GATEWAY, "browser_unavailable", detail),
    }
}

fn panel_browser_error_response(error: browser::BrowserError) -> Response {
    let (status, code, detail) = panel_browser_error(error);
    error_response(status, code, Some(detail))
}

fn panel_browser_error_kind(error: &browser::BrowserError) -> &'static str {
    if matches!(error, browser::BrowserError::UnknownTarget) {
        "refused"
    } else {
        "failed"
    }
}

/// Match Console's BrowserPane: Chrome's own pages and non-page targets cannot be driven or shown
/// as a workspace tab, even though Chrome includes them in `/json/list`.
fn panel_browser_targets(targets: &[browser::TargetInfo]) -> Vec<serde_json::Value> {
    const INTERNAL_SCHEMES: [&str; 5] = [
        "chrome://",
        "chrome-untrusted://",
        "devtools://",
        "edge://",
        "about:",
    ];
    targets
        .iter()
        .filter(|target| {
            target.kind == "page"
                && !INTERNAL_SCHEMES
                    .iter()
                    .any(|scheme| target.url.to_lowercase().starts_with(scheme))
        })
        .map(|target| {
            serde_json::json!({
                "id": target.id,
                "title": target.title,
                "url": target.url,
                "type": target.kind,
            })
        })
        .collect()
}

fn panel_browser_cast_json(target: &str, frame: &browser::CastFrame) -> serde_json::Value {
    let padding = frame
        .data
        .as_bytes()
        .iter()
        .rev()
        .take_while(|byte| **byte == b'=')
        .count();
    let bytes = (frame.data.len() / 4)
        .saturating_mul(3)
        .saturating_sub(padding);
    serde_json::json!({
        "target": target,
        "data": frame.data,
        "bytes": bytes,
        "at_ms": frame.at_ms,
        "stream": true,
    })
}

fn panel_browser_screenshot_json(
    target: &str,
    screenshot: &browser::Screenshot,
    at_ms: u64,
) -> serde_json::Value {
    serde_json::json!({
        "target": target,
        "data": screenshot.data,
        "bytes": screenshot.bytes,
        "at_ms": at_ms,
        "stream": false,
    })
}

pub(crate) async fn panel_browser(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Query(query): Query<PanelBrowserTarget>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let session = match panel_browser_scope(&app, query.session.as_deref()) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    match app.browser.list_for_session(session).await {
        Ok(targets) => Json(serde_json::json!({
            "targets": panel_browser_targets(&targets),
        }))
        .into_response(),
        Err(error) => panel_browser_error_response(error),
    }
}

pub(crate) async fn panel_browser_open(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelBrowserOpen = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(url) = panel_browser_value(body.url.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_url", None);
    };
    let session = match panel_browser_scope(&app, body.session.as_deref()) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    let call = match panel_call_begin(&app, "browser.open", None).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app
        .browser
        .open_owned(url, session.map(str::to_owned))
        .await
    {
        Ok(target) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({ "target": target, "url": url })).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some(panel_browser_error_kind(&error))).await;
            panel_browser_error_response(error)
        }
    }
}

pub(crate) async fn panel_browser_navigate(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelBrowserNavigate = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(target) = panel_browser_value(body.target.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_target", None);
    };
    let Some(url) = panel_browser_value(body.url.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_url", None);
    };
    let session = match panel_browser_scope_for_target(&app, body.session.as_deref(), target) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    if let Err(response) = panel_browser_target(&app, target, session).await {
        return *response;
    }
    let call = match panel_call_begin(&app, "browser.navigate", None).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app.browser.navigate_for_session(target, url, session).await {
        Ok(()) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({
                "navigated": true,
                "target": target,
                "url": url,
            }))
            .into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some(panel_browser_error_kind(&error))).await;
            panel_browser_error_response(error)
        }
    }
}

pub(crate) async fn panel_browser_close(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelBrowserTarget = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(target) = panel_browser_value(body.target.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_target", None);
    };
    let session = match panel_browser_scope_for_target(&app, body.session.as_deref(), target) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    if let Err(response) = panel_browser_target(&app, target, session).await {
        return *response;
    }
    let call = match panel_call_begin(&app, "browser.close", None).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app.browser.close_for_session(target, session).await {
        Ok(()) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({ "closed": true, "target": target })).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some(panel_browser_error_kind(&error))).await;
            panel_browser_error_response(error)
        }
    }
}

pub(crate) async fn panel_browser_stop(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let call = match panel_call_begin(&app, "browser.shutdown", None).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    let stopped = app.browser.shutdown().await;
    panel_call_end(&app, call, None).await;
    Json(serde_json::json!({ "stopped": stopped })).into_response()
}

pub(crate) async fn panel_browser_cast(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Query(query): Query<PanelBrowserTarget>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(target) = panel_browser_value(query.target.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_target", None);
    };
    let session = match panel_browser_scope_for_target(&app, query.session.as_deref(), target) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    if let Err(response) = panel_browser_target(&app, target, session).await {
        return *response;
    }
    match app.browser.cast_for_session(target, session).await {
        Ok(frame) => Json(panel_browser_cast_json(target, &frame)).into_response(),
        Err(error) => panel_browser_error_response(error),
    }
}

pub(crate) async fn panel_browser_screenshot(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Query(query): Query<PanelBrowserTarget>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(target) = panel_browser_value(query.target.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_target", None);
    };
    let session = match panel_browser_scope_for_target(&app, query.session.as_deref(), target) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    if let Err(response) = panel_browser_target(&app, target, session).await {
        return *response;
    }
    match app.browser.screenshot_for_session(target, session).await {
        Ok(screenshot) => Json(panel_browser_screenshot_json(
            target,
            &screenshot,
            now_ms().max(0) as u64,
        ))
        .into_response(),
        Err(error) => panel_browser_error_response(error),
    }
}

pub(crate) async fn panel_browser_cast_stop(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelBrowserTarget = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_browser_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(target) = panel_browser_value(body.target.as_deref()) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_target", None);
    };
    let session = match panel_browser_scope_for_target(&app, body.session.as_deref(), target) {
        Ok(session) => session,
        Err(response) => return *response,
    };
    if let Err(response) = panel_browser_target(&app, target, session).await {
        return *response;
    }
    let stopped = app.browser.cast_stop(target).await;
    Json(serde_json::json!({ "stopped": stopped, "target": target })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::terminal;
    use crate::http::tests::*;
    use crate::http::{PANEL_TEST_TERMINAL, PANEL_TOKEN_HEADER};

    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use axum::body::Body;
    use axum::http::{header, Request};
    use axum::middleware;
    use axum::Router;
    use serde_json::{json, Value};

    struct BrowserApiFixture {
        app: Router,
        token: String,
        browser: Arc<browser::BrowserRegistry>,
        terminal: Arc<terminal::PtyRegistry>,
        txns: Arc<crate::txns::TxnRegistry>,
        _fixture: Fixture,
    }

    impl BrowserApiFixture {
        async fn new(label: &str) -> Self {
            let fixture = fixture(label, None);
            let chrome = install_failing_chrome(&fixture);
            Self::with_chrome(fixture, chrome).await
        }

        async fn with_chrome(fixture: Fixture, chrome: PathBuf) -> Self {
            fixture.store.save(&fixture.store.initial()).unwrap();
            let browser = Arc::new(browser::BrowserRegistry::with_chrome(
                &fixture.config.data,
                chrome,
            ));
            let (app, routed_browser, txns, _runs) =
                fixture.app_and_txns_with_browser(Arc::clone(&browser));
            assert!(
                Arc::ptr_eq(&browser, &routed_browser),
                "the panel router must retain the exact headless-only fixture registry"
            );
            let terminal = PANEL_TEST_TERMINAL
                .with(|slot| {
                    slot.borrow_mut()
                        .take()
                        .and_then(|terminal| terminal.upgrade())
                })
                .expect("the actual router retains its real terminal service");
            let (status, html) = send_raw(app.clone(), local(get("/panel", None))).await;
            assert_eq!(status, StatusCode::OK);
            let token = panel_meta(&html).expect("the panel supplies its boot token");
            Self {
                app,
                token,
                browser,
                terminal,
                txns,
                _fixture: fixture,
            }
        }

        fn request(
            &self,
            method: &str,
            path: &str,
            body: Option<Value>,
            token: Option<&str>,
            remote: bool,
        ) -> Request<Body> {
            let mut request = Request::builder().method(method).uri(path);
            if let Some(token) = token {
                request = request.header(PANEL_TOKEN_HEADER, token);
            }
            let mut request = if let Some(body) = body {
                request
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .expect("the request builds")
            } else {
                request.body(Body::empty()).expect("the request builds")
            };
            if remote {
                request
                    .extensions_mut()
                    .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
                request
            } else {
                local(request)
            }
        }

        async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
            send(
                self.app.clone(),
                self.request(method, path, body, Some(&self.token), false),
            )
            .await
        }

        async fn session(&self) -> String {
            let (status, value) = self
                .call(
                    "POST",
                    "/api/terminal/create",
                    Some(json!({"kind": "pty", "shell": "/bin/cat"})),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            value["id"].as_str().expect("a live session id").to_owned()
        }

        async fn list(&self, session: &str) -> Vec<String> {
            let (status, value) = self
                .call(
                    "GET",
                    &format!("/api/panel/browser?session={session}"),
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{value}");
            value["targets"]
                .as_array()
                .expect("targets")
                .iter()
                .filter_map(|target| target["id"].as_str().map(str::to_owned))
                .collect()
        }

        fn audit(&self) -> Vec<Value> {
            fs::read_to_string(self._fixture.config.data.join("events.jsonl"))
                .unwrap_or_default()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }
    }

    fn local(mut request: Request<Body>) -> Request<Body> {
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
        request
    }

    /// A fixture-local executable that exits before DevTools answers. It is pinned into an
    /// explicit headless-only registry, so inherited browser environment cannot escape the test.
    fn install_failing_chrome(fixture: &Fixture) -> PathBuf {
        let current = fixture.config.install.join("browser").join("current");
        fs::create_dir_all(&current).expect("the fixture browser directory is creatable");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let chrome = current.join("chrome");
            fs::write(&chrome, "#!/bin/sh\nexit 1\n").expect("the fake Chrome is written");
            fs::set_permissions(&chrome, fs::Permissions::from_mode(0o755))
                .expect("the fake Chrome is executable");
            chrome
        }
        #[cfg(not(unix))]
        {
            let chrome = current.join("chrome.exe");
            fs::write(&chrome, b"not a Windows executable").expect("the fake Chrome is written");
            chrome
        }
    }

    #[tokio::test]
    async fn panel_browser_api_requires_panel_token_and_loopback_peer() {
        let fixture = BrowserApiFixture::new("panel-browser-api-auth").await;
        let routes = [
            ("GET", "/api/panel/browser", None),
            (
                "POST",
                "/api/panel/browser/open",
                Some(json!({"url": "https://example.com"})),
            ),
            (
                "POST",
                "/api/panel/browser/navigate",
                Some(json!({"target": "target-a", "url": "https://example.com"})),
            ),
            (
                "POST",
                "/api/panel/browser/close",
                Some(json!({"target": "target-a"})),
            ),
            ("POST", "/api/panel/browser/stop", None),
            ("GET", "/api/panel/browser/cast?target=target-a", None),
            ("GET", "/api/panel/browser/screenshot?target=target-a", None),
            (
                "POST",
                "/api/panel/browser/cast/stop",
                Some(json!({"target": "target-a"})),
            ),
        ];

        for (method, path, body) in routes {
            let (status, value) = send(
                fixture.app.clone(),
                fixture.request(method, path, body.clone(), None, false),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {value}");
            assert_eq!(value["error"], "panel_only", "{method} {path}: {value}");

            let (status, value) = send(
                fixture.app.clone(),
                fixture.request(method, path, body, Some(&fixture.token), true),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {value}");
            assert_eq!(value["error"], "panel_only", "{method} {path}: {value}");
        }
    }

    #[tokio::test]
    async fn panel_browser_api_rejects_empty_inputs_before_launching_chrome() {
        let fixture = BrowserApiFixture::new("panel-browser-api-validation").await;
        let cases: [(&str, &str, Option<Value>, &str); 8] = [
            (
                "POST",
                "/api/panel/browser/open",
                Some(json!({"url": "  ", "session": "machine"})),
                "invalid_url",
            ),
            (
                "POST",
                "/api/panel/browser/navigate",
                Some(json!({"target": "", "url": "https://example.com", "session": "machine"})),
                "invalid_target",
            ),
            (
                "POST",
                "/api/panel/browser/navigate",
                Some(json!({"target": "target-a", "url": "", "session": "machine"})),
                "invalid_url",
            ),
            (
                "POST",
                "/api/panel/browser/close",
                Some(json!({"target": "  ", "session": "machine"})),
                "invalid_target",
            ),
            (
                "GET",
                "/api/panel/browser/cast?session=machine",
                None,
                "invalid_target",
            ),
            (
                "GET",
                "/api/panel/browser/cast?target=&session=machine",
                None,
                "invalid_target",
            ),
            (
                "GET",
                "/api/panel/browser/screenshot?target=&session=machine",
                None,
                "invalid_target",
            ),
            (
                "POST",
                "/api/panel/browser/cast/stop",
                Some(json!({"target": "", "session": "machine"})),
                "invalid_target",
            ),
        ];

        for (method, path, body, code) in cases {
            let (status, value) = fixture.call(method, path, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path}: {value}");
            assert_eq!(value["error"], code, "{method} {path}: {value}");
        }
        assert!(fixture.audit().is_empty(), "validation does not dispatch");
    }

    #[tokio::test]
    async fn panel_browser_api_requires_an_explicit_session_scope() {
        let fixture = BrowserApiFixture::new("panel-browser-api-session-required").await;
        for (method, path, body) in [
            ("GET", "/api/panel/browser".to_owned(), None),
            (
                "POST",
                "/api/panel/browser/open".to_owned(),
                Some(json!({"url": "https://example.com"})),
            ),
            (
                "POST",
                "/api/panel/browser/navigate".to_owned(),
                Some(json!({"target": "target-a", "url": "https://example.com"})),
            ),
            (
                "POST",
                "/api/panel/browser/close".to_owned(),
                Some(json!({"target": "target-a"})),
            ),
            (
                "GET",
                "/api/panel/browser/cast?target=target-a".to_owned(),
                None,
            ),
            (
                "GET",
                "/api/panel/browser/screenshot?target=target-a".to_owned(),
                None,
            ),
            (
                "POST",
                "/api/panel/browser/cast/stop".to_owned(),
                Some(json!({"target": "target-a"})),
            ),
        ] {
            let (status, value) = fixture.call(method, &path, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path}: {value}");
            assert_eq!(value["error"], "invalid_session", "{value}");
        }
        assert!(
            fixture.audit().is_empty(),
            "scope validation does not dispatch or audit"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn panel_browser_api_target_ownership_is_sufficient_session_evidence() {
        let Some(chrome) = browser::chrome_or_skip() else {
            return;
        };
        let _gate = browser::launch_gate().await;
        let fixture = BrowserApiFixture::with_chrome(
            fixture("panel-browser-api-owner-only-evidence", None),
            chrome,
        )
        .await;
        let session = "session-owned-only";
        let wrong_session = "session-owned-only-wrong";
        let target = fixture
            .browser
            .open_owned(
                "data:text/html,<title>ownership only</title>",
                Some(session.to_owned()),
            )
            .await
            .expect("the registry records target ownership without other Session evidence");

        assert!(
            fixture
                .terminal
                .list()
                .iter()
                .all(|entry| entry.id.as_str() != session),
            "the owning Session has no live Terminal"
        );
        assert!(
            fixture
                .txns
                .working()
                .iter()
                .all(|txn| txn.session().map(|entry| entry.as_str()) != Some(session)),
            "the owning Session has no working transaction"
        );
        assert!(
            fixture
                .audit()
                .iter()
                .all(|row| !row.to_string().contains(session)),
            "the owning Session has no audit row"
        );

        let (status, value) = fixture
            .call(
                "GET",
                &format!("/api/panel/browser/screenshot?target={target}&session={session}"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        assert_eq!(value["target"], target);
        assert_eq!(value["stream"], false);
        assert!(!value["data"].as_str().expect("screenshot data").is_empty());

        let (status, value) = fixture
            .call(
                "GET",
                &format!("/api/panel/browser/cast?target={target}&session={wrong_session}"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
        assert_eq!(value["error"], "unknown_session", "{value}");
    }

    /// The longest one readiness probe may run before the wait counts it as a miss and samples
    /// again. A probe that parks forever must not eat the whole budget: the deadline bounds the
    /// wait, not a single sample, or a later probe that would have answered never gets a turn.
    const PROBE_SLICE: Duration = Duration::from_secs(2);

    /// Poll a readiness condition until it succeeds or the budget expires. Every probe is
    /// bounded by a slice of the remaining time, so a CDP endpoint that hangs cannot turn a
    /// bounded test into an unbounded one and cannot starve the probes after it; the failure
    /// records the last observation and the poll count.
    async fn wait_for_ready<F, Fut>(
        timeout: Duration,
        interval: Duration,
        mut probe: F,
    ) -> Result<usize, String>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<(), String>>,
    {
        let deadline = tokio::time::Instant::now() + timeout;
        let expired = |polls: usize, last: &str| {
            format!(
                "readiness did not settle within {} ms after {polls} polls; last: {last}",
                timeout.as_millis()
            )
        };
        let mut polls = 0usize;
        let mut last = "the condition was never sampled".to_owned();
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(expired(polls, &last));
            }
            polls += 1;
            let slice = remaining.min(PROBE_SLICE);
            match tokio::time::timeout(slice, probe()).await {
                Ok(Ok(())) => return Ok(polls),
                Ok(Err(reason)) => last = reason,
                Err(_) => last = format!("the probe did not answer within its {slice:?} slice"),
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(expired(polls, &last));
            }
            tokio::time::sleep(interval.min(remaining)).await;
        }
    }

    /// Start a screencast and wait for Chrome's first frame before the route asks for one.
    /// The route itself only waits `CAST_WAIT_MS` (2000 ms); a loaded runner can miss that
    /// window even though the endpoint is healthy. Each retry reuses the running reader, so
    /// the bounded loop never weakens the route's own OK/target assertion below.
    #[cfg(target_os = "linux")]
    async fn wait_for_cast_ready(
        browser: &browser::BrowserRegistry,
        target: &str,
    ) -> Result<usize, String> {
        wait_for_ready(
            Duration::from_secs(12),
            Duration::from_millis(100),
            || async move {
                browser
                    .cast(target)
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            },
        )
        .await
    }

    /// A bounded readiness wait must keep polling until the condition arrives; a one-shot
    /// sample would fail here on the third attempt.
    #[tokio::test]
    async fn readiness_wait_polls_until_the_condition_arrives() {
        let attempts = std::sync::Arc::new(AtomicU64::new(0));
        let result = wait_for_ready(Duration::from_secs(2), Duration::from_millis(10), || {
            let attempts = std::sync::Arc::clone(&attempts);
            async move {
                let seen = attempts.fetch_add(1, Ordering::Relaxed);
                if seen < 3 {
                    Err("no frame yet".to_owned())
                } else {
                    Ok(())
                }
            }
        })
        .await;
        assert_eq!(result, Ok(4), "late readiness is still readiness");
    }

    /// ONE HUNG PROBE MUST NOT EAT THE WHOLE BUDGET. The first sample never answers; if it ran
    /// against the remaining deadline the wait would expire without asking again, even though
    /// the very next sample succeeds. The virtual clock keeps the proof instant.
    #[tokio::test(start_paused = true)]
    async fn a_hung_probe_does_not_starve_the_next_one() {
        let attempts = std::sync::Arc::new(AtomicU64::new(0));
        let result = wait_for_ready(Duration::from_secs(12), Duration::from_millis(100), || {
            let attempts = std::sync::Arc::clone(&attempts);
            async move {
                if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                    std::future::pending::<()>().await;
                }
                Ok(())
            }
        })
        .await;
        assert_eq!(
            result,
            Ok(2),
            "the second probe still gets a turn after a hung first one"
        );
    }

    /// A condition that never arrives must fail closed with its last observation, not pass.
    #[tokio::test]
    async fn readiness_wait_fails_closed_with_the_last_observation() {
        let result = wait_for_ready(
            Duration::from_millis(120),
            Duration::from_millis(10),
            || async { Err::<(), _>("the CDP endpoint is still silent".to_owned()) },
        )
        .await;
        let failure = result.expect_err("a condition that never arrives is a failure");
        assert!(
            failure.contains("the CDP endpoint is still silent"),
            "the last state is recorded: {failure}"
        );
        assert!(
            failure.contains("after"),
            "the poll count is recorded: {failure}"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn panel_browser_api_isolates_targets_by_session_and_machine_work() {
        let Some(chrome) = browser::chrome_or_skip() else {
            return;
        };
        let _gate = browser::launch_gate().await;
        let fixture = BrowserApiFixture::with_chrome(
            fixture("panel-browser-api-owned-targets", None),
            chrome,
        )
        .await;
        let session_a = fixture.session().await;
        let session_b = fixture.session().await;
        let open = |session: &str, title: &str| json!({"url": format!("data:text/html,<title>{title}</title>"), "session": session});
        let (status, value) = fixture
            .call(
                "POST",
                "/api/panel/browser/open",
                Some(open(&session_a, "A")),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        let target_a = value["target"].as_str().expect("A target").to_owned();
        let (status, value) = fixture
            .call(
                "POST",
                "/api/panel/browser/open",
                Some(open(&session_b, "B")),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        let target_b = value["target"].as_str().expect("B target").to_owned();
        let (status, value) = fixture
            .call(
                "POST",
                "/api/panel/browser/open",
                Some(open("machine", "Machine")),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        let machine_target = value["target"].as_str().expect("Machine target").to_owned();
        let pre_change_target = fixture
            .browser
            .open("data:text/html,<title>Pre-change</title>")
            .await
            .expect("an unattributed registry caller opens a tab");

        assert_eq!(fixture.list(&session_a).await, vec![target_a.clone()]);
        assert_eq!(fixture.list(&session_b).await, vec![target_b.clone()]);
        let machine_ids = fixture.list("machine").await;
        assert!(machine_ids.contains(&machine_target) && machine_ids.contains(&pre_change_target));
        assert!(!machine_ids.contains(&target_a) && !machine_ids.contains(&target_b));

        for (method, path, body) in [
            (
                "POST",
                "/api/panel/browser/navigate".to_owned(),
                Some(
                    json!({"target": target_a, "url": "data:text/html,<title>cross</title>", "session": session_b}),
                ),
            ),
            (
                "POST",
                "/api/panel/browser/close".to_owned(),
                Some(json!({"target": target_a, "session": session_b})),
            ),
            (
                "GET",
                format!("/api/panel/browser/cast?target={target_a}&session={session_b}"),
                None,
            ),
            (
                "GET",
                format!("/api/panel/browser/screenshot?target={target_a}&session={session_b}"),
                None,
            ),
        ] {
            let (status, value) = fixture.call(method, &path, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {value}");
            assert_eq!(value["error"], "target_session_mismatch", "{value}");
        }
        assert_eq!(
            fixture.list(&session_a).await,
            vec![target_a.clone()],
            "cross-Session actions did not touch A"
        );

        // Chrome's first screencast frame can miss the route's 2000 ms window on a loaded
        // runner. Prime the stream under a 12 s bound first; the route still has to answer OK
        // with A's target, so this replaces a race, not an assertion.
        let cast_ready = wait_for_cast_ready(&fixture.browser, &target_a).await;
        assert!(
            cast_ready.is_ok(),
            "Chrome never produced A's first screencast frame: {cast_ready:?}"
        );
        let (status, value) = fixture
            .call(
                "GET",
                &format!("/api/panel/browser/cast?target={target_a}&session={session_a}"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        assert_eq!(value["target"], target_a);
        let (status, value) = fixture
            .call(
                "GET",
                &format!("/api/panel/browser/screenshot?target={target_a}&session={session_a}"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        assert_eq!(value["target"], target_a);

        let (status, value) = fixture
            .call(
                "POST",
                "/api/panel/browser/open",
                Some(json!({"url": "data:text/html,<title>unknown</title>", "session": "session-missing"})),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
        assert_eq!(value["error"], "unknown_session");

        let (status, value) = fixture
            .call(
                "POST",
                "/api/panel/browser/close",
                Some(json!({"target": target_b, "session": session_b})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        // Chrome's target list lags Target.closeTarget. Ownership is removed before that list
        // settles, so wait for this exact target in the registry's unfiltered list to disappear.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while fixture
            .browser
            .list_existing()
            .await
            .expect("the live Browser target list reads")
            .iter()
            .any(|target| target.id == target_b)
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the closed Browser target did not leave Chrome's unfiltered target list"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let (status, value) = fixture
            .call(
                "POST",
                "/api/panel/browser/close",
                Some(json!({"target": target_b, "session": session_b})),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
        assert_eq!(value["error"], "unknown_target");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn panel_browser_api_stale_read_paused_before_stop_cannot_relaunch_chrome() {
        let Some(chrome) = browser::chrome_or_skip() else {
            return;
        };
        let _gate = browser::launch_gate().await;
        let fixture =
            BrowserApiFixture::with_chrome(fixture("panel-browser-api-stale-read", None), chrome)
                .await;
        let (status, value) = fixture
            .call(
                "POST",
                "/api/panel/browser/open",
                Some(json!({"url": "data:text/html,<title>stale</title>", "session": "machine"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        assert!(fixture.browser.pid().is_some());

        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let paused_app = fixture.app.clone().layer(middleware::from_fn({
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            move |request: Request<Body>, next: axum::middleware::Next| {
                let entered = Arc::clone(&entered);
                let release = Arc::clone(&release);
                async move {
                    if request.uri().path() == "/api/panel/browser" {
                        entered.notify_one();
                        release.notified().await;
                    }
                    next.run(request).await
                }
            }
        }));
        let request = fixture.request(
            "GET",
            "/api/panel/browser?session=machine",
            None,
            Some(&fixture.token),
            false,
        );
        let stale = tokio::spawn(async move { send(paused_app, request).await });
        entered.notified().await;
        let (status, value) = fixture.call("POST", "/api/panel/browser/stop", None).await;
        assert_eq!(status, StatusCode::OK, "{value}");
        assert!(fixture.browser.pid().is_none(), "real Stop ended Chrome");
        release.notify_one();
        let (status, value) = stale.await.expect("the stale read finishes");
        assert_eq!(status, StatusCode::CONFLICT, "{value}");
        assert_eq!(value["error"], "browser_stopped");
        assert!(
            fixture.browser.pid().is_none(),
            "the released stale read recreated Chrome"
        );
    }

    #[tokio::test]
    async fn panel_browser_api_maps_launch_failure_and_audits_only_actions() {
        let fixture = BrowserApiFixture::new("panel-browser-api-launch").await;

        let (status, value) = fixture
            .call("GET", "/api/panel/browser?session=machine", None)
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{value}");
        assert_eq!(value["error"], "browser_stopped");

        let (status, value) = fixture
            .call(
                "POST",
                "/api/panel/browser/open",
                Some(json!({"url": "https://example.com", "session": "machine"})),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{value}");
        assert_eq!(value["error"], "browser_unavailable");
        // Windows' invalid-PE fixture fails at spawn as BrowserError::Spawn ("cannot start ..."),
        // while Unix's script exits as BrowserError::Launch ("the browser did not start: ...").
        #[cfg(unix)]
        assert!(
            value["detail"].as_str().is_some_and(
                |detail| detail.contains("the browser did not start: chrome exited with")
            ),
            "the launch failure names the browser start: {value}"
        );
        #[cfg(not(unix))]
        assert!(
            value["detail"]
                .as_str()
                .is_some_and(|detail| detail.starts_with("cannot start ")),
            "the launch failure names the spawn error: {value}"
        );

        for (method, path, body) in [
            (
                "POST",
                "/api/panel/browser/navigate",
                Some(
                    json!({"target": "target-a", "url": "https://example.com", "session": "machine"}),
                ),
            ),
            (
                "POST",
                "/api/panel/browser/close",
                Some(json!({"target": "target-a", "session": "machine"})),
            ),
        ] {
            let (status, value) = fixture.call(method, path, body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{method} {path}: {value}");
            assert_eq!(value["error"], "browser_stopped");
        }
        let (status, value) = fixture.call("POST", "/api/panel/browser/stop", None).await;
        assert_eq!(status, StatusCode::OK, "{value}");
        assert_eq!(value["stopped"], false);

        for (method, path, body) in [
            (
                "GET",
                "/api/panel/browser/cast?target=target-a&session=machine",
                None,
            ),
            (
                "GET",
                "/api/panel/browser/screenshot?target=target-a&session=machine",
                None,
            ),
            (
                "POST",
                "/api/panel/browser/cast/stop",
                Some(json!({"target": "target-a", "session": "machine"})),
            ),
        ] {
            let _ = fixture.call(method, path, body).await;
        }

        let audit = fixture.audit();
        let tools: Vec<&str> = audit
            .iter()
            .filter(|line| line["event"] == "begin" && line["transport"] == "panel")
            .filter_map(|line| line["tool"].as_str())
            .collect();
        assert_eq!(
            tools,
            ["browser.open", "browser.shutdown"],
            "polling and cast cleanup leave no audit rows: {audit:?}"
        );
    }

    #[test]
    fn panel_browser_api_maps_unknown_target_and_unavailable_errors() {
        let (status, code, detail) = panel_browser_error(browser::BrowserError::Stopped);
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(code, "browser_stopped");
        assert_eq!(detail, "the browser is stopped; open a tab to start it");

        let (status, code, detail) = panel_browser_error(browser::BrowserError::UnknownTarget);
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(code, "unknown_target");
        assert_eq!(
            detail,
            "the target is not an open page in this browser; use browser.list"
        );

        let cases = [
            (
                browser::BrowserError::ChromeNotFound,
                "no Chrome, Chromium or Edge was found; install one or set SUMMRISE_CHROME to its executable",
            ),
            (
                browser::BrowserError::Spawn {
                    path: "/fake/chrome".to_owned(),
                    message: "permission denied".to_owned(),
                },
                "cannot start /fake/chrome: permission denied",
            ),
            (
                browser::BrowserError::Launch("chrome exited".to_owned()),
                "the browser did not start: chrome exited",
            ),
            (
                browser::BrowserError::Timeout {
                    method: "Page.navigate",
                    timeout_ms: 10_000,
                },
                "Page.navigate did not answer within 10000 ms",
            ),
            (
                browser::BrowserError::Protocol {
                    method: "Page.navigate",
                    message: "no target".to_owned(),
                },
                "Page.navigate failed: no target",
            ),
        ];
        for (error, expected_detail) in cases {
            let (status, code, detail) = panel_browser_error(error);
            assert_eq!(status, StatusCode::BAD_GATEWAY);
            assert_eq!(code, "browser_unavailable");
            assert_eq!(detail, expected_detail);
        }
    }

    #[test]
    fn panel_browser_api_filters_chrome_internal_targets_like_the_console() {
        let targets = vec![
            browser::TargetInfo {
                id: "page-a".to_owned(),
                title: "Example".to_owned(),
                url: "https://example.com".to_owned(),
                kind: "page".to_owned(),
            },
            browser::TargetInfo {
                id: "newtab".to_owned(),
                title: "New Tab".to_owned(),
                url: "chrome://newtab/".to_owned(),
                kind: "page".to_owned(),
            },
            browser::TargetInfo {
                id: "untrusted".to_owned(),
                title: "Omnibox".to_owned(),
                url: "CHROME-UNTRUSTED://new-tab-page".to_owned(),
                kind: "page".to_owned(),
            },
            browser::TargetInfo {
                id: "devtools".to_owned(),
                title: "DevTools".to_owned(),
                url: "devtools://devtools/bundled/inspector.html".to_owned(),
                kind: "page".to_owned(),
            },
            browser::TargetInfo {
                id: "edge".to_owned(),
                title: "Edge".to_owned(),
                url: "edge://newtab/".to_owned(),
                kind: "page".to_owned(),
            },
            browser::TargetInfo {
                id: "blank".to_owned(),
                title: "Blank".to_owned(),
                url: "about:blank".to_owned(),
                kind: "page".to_owned(),
            },
            browser::TargetInfo {
                id: "worker".to_owned(),
                title: "Worker".to_owned(),
                url: "https://example.com/sw.js".to_owned(),
                kind: "service_worker".to_owned(),
            },
            browser::TargetInfo {
                id: "page-b".to_owned(),
                title: "HTTP".to_owned(),
                url: "http://example.net".to_owned(),
                kind: "page".to_owned(),
            },
        ];

        assert_eq!(
            panel_browser_targets(&targets),
            vec![
                json!({
                    "id": "page-a",
                    "title": "Example",
                    "url": "https://example.com",
                    "type": "page",
                }),
                json!({
                    "id": "page-b",
                    "title": "HTTP",
                    "url": "http://example.net",
                    "type": "page",
                }),
            ]
        );
    }

    #[test]
    fn panel_browser_api_frame_json_names_the_requested_target() {
        let frame = browser::CastFrame {
            data: "aGVsbG8=".to_owned(),
            width: 640,
            height: 480,
            at_ms: 123,
        };
        assert_eq!(
            panel_browser_cast_json("target-a", &frame),
            json!({
                "target": "target-a",
                "data": "aGVsbG8=",
                "bytes": 5,
                "at_ms": 123,
                "stream": true,
            })
        );

        let screenshot = browser::Screenshot {
            data: "iVBORw0KGgo=".to_owned(),
            bytes: 8,
        };
        assert_eq!(
            panel_browser_screenshot_json("target-b", &screenshot, 456),
            json!({
                "target": "target-b",
                "data": "iVBORw0KGgo=",
                "bytes": 8,
                "at_ms": 456,
                "stream": false,
            })
        );
    }
}
