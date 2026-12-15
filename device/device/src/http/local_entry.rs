//! The local entry's own probes that need process facts: `/health` (`LocalHealth`) and
//! `/session` (the page's `scope: "local"` signal), plus the closed local 404.
//!
//! A child of [`super`]: `http.rs` keeps the shared handlers and router; these three answer from
//! the process's state/release/role/identity facts and are mounted by `router.rs`.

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
/// `device_id` is this device's own node id (the Ed25519 identity's public hex); `hub_origin`
/// is present only when an origin was recorded at enrollment/install, as a navigation pointer
/// the local entry never contacts.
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
    if let Some(origin) = &app.hub_origin {
        body.insert("hub_origin".to_owned(), Value::String(origin.clone()));
    }
    let mut response = Json(Value::Object(body)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
