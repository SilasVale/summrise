//! The local entry's own probes that need process facts: `/health` (`LocalHealth`), `/session`
//! (the page's `scope: "local"` signal plus this machine's name and release version), and the
//! closed local 404.
//!
//! A child of [`super`]: `http.rs` keeps the shared handlers and router; these answer from the
//! process's state/release/role/identity facts and are mounted by `router.rs`.

use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::Value;

use super::app_state::AppState;
use super::readiness::readiness;
use super::status_wire::{error_response, LocalHealth};
use super::uptime_secs;

/// The closed local answer for a path the local entry does not mount: the local route table is
/// closed, so a hub control/fleet/target path and an unknown path get the same 404, no state
/// change and no mesh dial.
pub(super) async fn local_not_found() -> Response {
    error_response(StatusCode::NOT_FOUND, "not_found", None)
}

/// `GET /health` on the local entry: the page's health shape with the role/scope facts.
///
/// The local entry serves no fleet, so `devices` is zero; the page branches on `scope` before
/// reading a machine row. Readiness follows the state document, like `/api/health`.
pub(super) async fn local_health(State(app): State<AppState>) -> Response {
    let state = app.store.load();
    let state_error = state.as_ref().err().map(|error| error.to_string());
    let (code, degraded) = readiness(state_error.as_deref(), crate::node::pin_persist_degraded());
    if let Some(degraded) = degraded {
        match &state {
            Err(error) => eprintln!("summrise-device: /health is degraded: {error}"),
            Ok(_) => eprintln!("summrise-device: /health is degraded: {}", degraded.reason),
        }
        return (code, Json(degraded)).into_response();
    }
    let state = state.expect("a ready readiness means the store loaded");
    Json(LocalHealth {
        status: "ok",
        version: app.release.version.clone(),
        role: app.role.as_str(),
        scope: "local",
        uptime_s: uptime_secs(&state.service.started_at).unwrap_or(0),
        devices: 0,
    })
    .into_response()
}

/// `GET /session` on the local entry: the one scope signal the page reads (`scope: "local"`,
/// `via: "local"`, `authenticated: true`). There is no sign-in, no cookie and no session store
/// locally; the loopback listener and the local-workspace trust boundary are the proof.
///
/// `device_id` is this device's own node id (the Ed25519 identity's public hex). The retired
/// public console origin is never reported: 2.2.0 has no hub origin, and a stale deployment link
/// on an upgraded machine must not leak one into this local session. `name` is this machine's
/// hostname (best-effort: omitted when the OS cannot report one) and `version` is the release
/// version the process was started with, so the page can title the machine and its tray without
/// a second read.
pub(super) async fn local_session(State(app): State<AppState>) -> Response {
    let device_id = crate::identity::load_or_mint(&app.data)
        .ok()
        .map(|identity| identity.public_hex());
    let mut body = serde_json::Map::new();
    body.insert("authenticated".to_owned(), Value::Bool(true));
    body.insert("email".to_owned(), Value::Null);
    body.insert("via".to_owned(), Value::String("local".to_owned()));
    body.insert("scope".to_owned(), Value::String("local".to_owned()));
    if let Some(device_id) = device_id {
        body.insert("device_id".to_owned(), Value::String(device_id));
    }
    if let Some(name) = local_machine_name() {
        body.insert("name".to_owned(), Value::String(name));
    }
    body.insert(
        "version".to_owned(),
        Value::String(app.release.version.clone()),
    );
    let mut response = Json(Value::Object(body)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// This machine's hostname, best-effort and non-fatal: `COMPUTERNAME` on Windows, and
/// `/etc/hostname` then `gethostname(2)` on Unix. `None` when the OS will not say, never an error:
/// a fact that cannot be read is omitted rather than invented.
fn local_machine_name() -> Option<String> {
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME")
            .ok()
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
    }
    #[cfg(unix)]
    {
        std::fs::read_to_string("/etc/hostname")
            .ok()
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .or_else(|| {
                nix::unistd::gethostname()
                    .ok()
                    .and_then(|name| name.into_string().ok())
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty())
            })
    }
    #[cfg(not(any(windows, unix)))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{fixture, get, token_hex};
    use axum::http::StatusCode;
    use serde_json::Value;
    use tower::ServiceExt;

    #[tokio::test]
    async fn the_local_session_carries_the_machines_name_and_release_version_without_a_cookie() {
        let fixture = fixture("local-session-facts", Some(&token_hex()));
        let expected_version = fixture.config.release().version;
        let response = fixture
            .app()
            .oneshot(get("/session", None))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            response.headers().get(header::SET_COOKIE).is_none(),
            "the local /session sets no cookie: {:?}",
            response.headers()
        );
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the session body is readable");
        let session: Value = serde_json::from_slice(&bytes).expect("the session body is JSON");

        assert_eq!(session["authenticated"], true, "{session}");
        assert_eq!(session["email"], Value::Null, "{session}");
        assert_eq!(session["via"], "local", "{session}");
        assert_eq!(session["scope"], "local", "{session}");
        assert!(
            session["device_id"]
                .as_str()
                .is_some_and(|id| id.len() == 64),
            "the local session names this device's own identity: {session}"
        );
        assert_eq!(
            session["version"], expected_version,
            "the session carries the release version the process was started with: {session}"
        );
        assert_eq!(
            session["name"].as_str().map(str::to_owned),
            local_machine_name(),
            "the session name is this machine's own hostname: {session}"
        );
        assert!(
            session["name"]
                .as_str()
                .is_some_and(|name| !name.trim().is_empty()),
            "the host machine reports a non-empty name on the test host: {session}"
        );
    }

    /// **O8: THE LOCAL PAGE CARRIES ANTI-FRAMING AND NO-STORE; THE JSON PROBES DO NOT.**
    ///
    /// The local router mounts no `entry::door` header layer, so the page response itself carries
    /// the headers on `/` and `/app`. The page's JSON/health probes keep their existing answer
    /// shape and do not gain an HTML policy.
    #[tokio::test]
    async fn the_local_page_sends_the_anti_framing_and_no_store_headers() {
        let fixture = fixture("local-page-headers", Some(&token_hex()));
        for path in ["/", "/app"] {
            let response = fixture
                .app()
                .oneshot(get(path, None))
                .await
                .expect("the router answers");
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(
                response.headers().get(header::CONTENT_TYPE).unwrap(),
                "text/html; charset=utf-8",
                "{path} still serves the embedded page"
            );
            assert_eq!(
                response
                    .headers()
                    .get("x-frame-options")
                    .and_then(|value| value.to_str().ok()),
                Some("DENY"),
                "{path}: the page refuses framing"
            );
            assert_eq!(
                response
                    .headers()
                    .get("content-security-policy")
                    .and_then(|value| value.to_str().ok()),
                Some("frame-ancestors 'none'"),
                "{path}: the CSP is the frame-ancestors rule only"
            );
            assert_eq!(
                response
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .and_then(|value| value.to_str().ok()),
                Some("no-store"),
                "{path}: the page is never stored"
            );
        }
        for path in ["/health", "/api/health", "/api/status", "/session"] {
            let response = fixture
                .app()
                .oneshot(get(path, None))
                .await
                .expect("the router answers");
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert!(
                response.headers().get("x-frame-options").is_none(),
                "{path} does not gain the page's X-Frame-Options: {:?}",
                response.headers()
            );
            assert!(
                response.headers().get("content-security-policy").is_none(),
                "{path} does not gain the page's CSP: {:?}",
                response.headers()
            );
        }
    }
}
