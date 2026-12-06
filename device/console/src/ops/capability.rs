//! Per-viewer capability gate for the `/ops/*` namespace.
//!
//! The gate lives here as a pure decision so it can be tested without a console; `http.rs` installs
//! it as axum middleware that inserts the [`Viewer`] parsed from request headers into extensions.
//! At M0 those headers are client-supplied and unverified (safe only while the flag defaults to
//! `off`); they must be set by the trusted operator/edge gate before `relay` ships. Legacy paths take
//! the pass-through branch and never read a capability header.

use axum::body::Bytes;
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::{is_ops_path, OpsMode, Viewer};

/// Why a viewer was refused. Each has a stable wire code the UI can switch on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// `SUMMRISE_OPS_STREAM=off`: no new transport, no ops facts.
    Disabled,
    /// A Bearer is required on `/ops/heartbeat` and was absent. The gate verifies it as an
    /// operator principal before this decision runs; this variant is only the shape's guard.
    BearerRequired,
    /// The viewer has no read grant at all.
    NoView,
    /// An action needs a grant the viewer does not hold.
    Missing(&'static str),
}

impl Refusal {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Refusal::Disabled => "ops_disabled",
            Refusal::BearerRequired => "bearer_required",
            Refusal::NoView => "capability_refused",
            Refusal::Missing(_) => "capability_refused",
        }
    }

    pub(crate) fn status(self) -> StatusCode {
        match self {
            Refusal::Disabled => StatusCode::SERVICE_UNAVAILABLE,
            Refusal::BearerRequired => StatusCode::UNAUTHORIZED,
            _ => StatusCode::FORBIDDEN,
        }
    }

    pub(crate) fn into_response(self) -> Response {
        let needed = match self {
            Refusal::Missing(grant) => Some(grant),
            _ => None,
        };
        let mut body = json!({ "error": self.code() });
        if let Some(grant) = needed {
            body["required"] = json!(grant);
        }
        (self.status(), Json(body)).into_response()
    }
}

fn readable(viewer: &Viewer) -> bool {
    viewer.can(Viewer::VIEW) || viewer.can(Viewer::REDACTED)
}

/// The route-level decision. `/ops/health` is a diagnostic shape and is always answerable; every
/// other route needs a read grant, and a streaming route also needs the flag enabled. The heartbeat
/// is a host push, not a viewer read, so it needs the scoped `agent:heartbeat` grant; the grant is
/// derived from the verified principal in the gate, never from a header the caller sent.
pub(crate) fn authorize(
    viewer: &Viewer,
    path: &str,
    mode: OpsMode,
    has_bearer: bool,
) -> Result<(), Refusal> {
    if !is_ops_path(path) {
        return Ok(());
    }
    if path == "/ops/health" {
        return Ok(());
    }
    // Takeover is an action, not a read: the takeover grant is checked here (again at use time in
    // `ops::takeover`), and a plain redacted viewer cannot reach the door at all.
    if path == "/ops/takeover" {
        if !mode.streams_enabled() {
            return Err(Refusal::Disabled);
        }
        return authorize_action(viewer, Viewer::TAKEOVER);
    }
    if path == "/ops/heartbeat" {
        if !has_bearer {
            return Err(Refusal::BearerRequired);
        }
        return if viewer.can(Viewer::HEARTBEAT) {
            Ok(())
        } else {
            Err(Refusal::Missing(Viewer::HEARTBEAT))
        };
    }
    if !readable(viewer) {
        return Err(Refusal::NoView);
    }
    if !mode.streams_enabled() {
        return Err(Refusal::Disabled);
    }
    Ok(())
}

/// Duplex actions are checked again at use time, not only at subscribe (backend §5). The M1
/// takeover and decision doors will call this; M0 only registers the routes that carry them.
#[allow(dead_code)]
pub(crate) fn authorize_action(viewer: &Viewer, grant: &'static str) -> Result<(), Refusal> {
    if viewer.can(grant) {
        Ok(())
    } else {
        Err(Refusal::Missing(grant))
    }
}

/// `POST /ops/capability` — report the viewer the headers claim (unverified at M0), never mint a
/// grant from a request body. A client asking for `full` without `ops:view` is refused and audited.
pub(crate) fn answer(viewer: &Viewer, now_ms: u64, requested_full: bool) -> Result<Value, Refusal> {
    if requested_full && !viewer.can(Viewer::VIEW) {
        return Err(Refusal::Missing(Viewer::VIEW));
    }
    Ok(json!({
        "viewer": viewer.id,
        "grants": viewer.grants,
        "redacted": viewer.redacted(),
        "expires_at_ms": now_ms + 60 * 60 * 1000,
        "audited": true,
    }))
}

pub(crate) async fn handle(
    State(app): State<super::super::AppState>,
    Extension(viewer): Extension<Viewer>,
    body: Bytes,
) -> Response {
    // An empty or malformed body is a read-only report, never an elevation.
    let requested_full = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|value| value.get("full").and_then(Value::as_bool))
        .unwrap_or(false);
    let now_ms = (app.now)();
    let result = answer(&viewer, now_ms, requested_full);
    let status = match &result {
        Ok(_) => 200,
        Err(refusal) => refusal.status().as_u16(),
    };
    let detail = match &result {
        Ok(_) => None,
        Err(Refusal::Missing(grant)) => Some(*grant),
        Err(refusal) => Some(refusal.code()),
    };
    // Every subscribe/capability change is an audit line. Bodies and secrets are never stored.
    let _ = app
        .audit
        .append(&crate::audit::Entry {
            ts_ms: now_ms,
            kind: "ops_capability",
            device_id: None,
            status,
            detail,
            tool: None,
            txn: None,
            token_id: None,
            caller: Some(crate::audit::Caller::Client),
            machine_seq: None,
            trace: None,
            actor: None,
        })
        .await;
    match result {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_viewer_is_redacted_read_only() {
        let viewer = Viewer::default();
        assert!(viewer.redacted());
        assert!(authorize(&viewer, "/ops/query", OpsMode::Relay, false).is_ok());
        assert!(authorize(&viewer, "/ops/events", OpsMode::Relay, false).is_ok());
        assert_eq!(
            authorize_action(&viewer, Viewer::TAKEOVER),
            Err(Refusal::Missing(Viewer::TAKEOVER))
        );
        assert_eq!(
            authorize_action(&viewer, Viewer::AUDIT),
            Err(Refusal::Missing(Viewer::AUDIT))
        );
    }

    #[test]
    fn no_view_grant_is_refused_even_with_the_flag_on() {
        let viewer = Viewer {
            id: "probe".to_owned(),
            grants: vec!["agent:heartbeat".to_owned()],
        };
        assert_eq!(
            authorize(&viewer, "/ops/query", OpsMode::Relay, false),
            Err(Refusal::NoView)
        );
        let response = Refusal::NoView.into_response();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[test]
    fn off_mode_refuses_streams_but_health_answers() {
        let viewer = Viewer::default();
        assert_eq!(
            authorize(&viewer, "/ops/query", OpsMode::Off, false),
            Err(Refusal::Disabled)
        );
        assert!(authorize(&viewer, "/ops/health", OpsMode::Off, false).is_ok());
    }

    #[test]
    fn takeover_route_needs_the_takeover_grant_and_the_flag() {
        let reader = Viewer::default();
        assert_eq!(
            authorize(&reader, "/ops/takeover", OpsMode::Local, false),
            Err(Refusal::Missing(Viewer::TAKEOVER))
        );
        let actor = Viewer {
            id: "op".to_owned(),
            grants: vec![Viewer::TAKEOVER.to_owned()],
        };
        assert!(authorize(&actor, "/ops/takeover", OpsMode::Local, false).is_ok());
        assert_eq!(
            authorize(&actor, "/ops/takeover", OpsMode::Off, false),
            Err(Refusal::Disabled)
        );
    }

    #[test]
    fn heartbeat_needs_bearer_and_the_scoped_grant() {
        let viewer = Viewer::default();
        assert_eq!(
            authorize(&viewer, "/ops/heartbeat", OpsMode::Relay, false),
            Err(Refusal::BearerRequired)
        );
        assert_eq!(
            authorize(&viewer, "/ops/heartbeat", OpsMode::Relay, true),
            Err(Refusal::Missing(Viewer::HEARTBEAT))
        );
        let host = Viewer {
            id: "host".to_owned(),
            grants: vec![Viewer::HEARTBEAT.to_owned()],
        };
        assert!(authorize(&host, "/ops/heartbeat", OpsMode::Relay, true).is_ok());
    }

    #[test]
    fn explicit_full_capability_lifts_redaction_and_grants_actions() {
        let viewer = Viewer {
            id: "op".to_owned(),
            grants: vec![
                Viewer::VIEW.to_owned(),
                Viewer::TAKEOVER.to_owned(),
                Viewer::AUDIT.to_owned(),
            ],
        };
        assert!(!viewer.redacted());
        assert!(authorize_action(&viewer, Viewer::TAKEOVER).is_ok());
        assert!(authorize_action(&viewer, Viewer::AUDIT).is_ok());
    }

    #[test]
    fn capability_report_never_elevates_without_ops_view() {
        let redacted = Viewer::default();
        let granted = answer(&redacted, 1_000, false).expect("a read-only report is allowed");
        assert_eq!(granted["redacted"], true);
        assert_eq!(granted["expires_at_ms"], 1_000 + 3_600_000);
        assert_eq!(
            answer(&redacted, 1_000, true),
            Err(Refusal::Missing(Viewer::VIEW))
        );
        let full = Viewer {
            id: "op".to_owned(),
            grants: vec![Viewer::VIEW.to_owned()],
        };
        assert_eq!(answer(&full, 1_000, true).unwrap()["redacted"], false);
    }

    #[test]
    fn legacy_paths_are_never_intercepted() {
        let viewer = Viewer {
            id: "probe".to_owned(),
            grants: vec![],
        };
        for path in ["/events", "/audit", "/health", "/mcp", "/"] {
            assert!(
                authorize(&viewer, path, OpsMode::Off, false).is_ok(),
                "{path}"
            );
        }
    }
}
