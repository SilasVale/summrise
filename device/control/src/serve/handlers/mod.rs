//! The control route handlers, moved from the console's `http/*` modules.
//!
//! Every handler reads its caller from [`ControlCaller`](super::state::ControlCaller) (the
//! entry-verified principal extension), its state from the single [`ControlState`], and its
//! role from the verified principal's role: admin for the workspace/token/member writes,
//! operator for `/grants`, any verified member for the reads. No handler re-reads a session,
//! cookie, trusted-proxy header or token bearer for authority; none opens a channel, forwards
//! an MCP frame or consults a denial store. Refusals go through [`ApiError`](super::error::ApiError)
//! and audit rows through the injected [`ControlAudit`](crate::audit::ControlAudit).

pub mod access;
pub mod enrollment;
pub mod fleet;
pub mod members;
pub mod mesh;
pub mod mint;
pub mod peer;
pub mod tools;
pub mod workspace;

use axum::http::StatusCode;

use super::error::ApiError;
use super::state::ControlState;

/// The sentence fragment an audit row records for a grant's destructive consent, matching the
/// console's `consent_detail`.
pub(crate) fn consent_detail(allow_destructive: bool) -> &'static str {
    if allow_destructive {
        "allow_destructive=true"
    } else {
        "allow_destructive=false"
    }
}

/// Record one authenticated action through the state's audit sink with the console's row shape.
pub(crate) async fn record(
    state: &ControlState,
    kind: &'static str,
    device_id: Option<&str>,
    status: StatusCode,
    detail: Option<&'static str>,
) {
    state.record(kind, device_id, status, detail).await;
}

/// Audit an authenticated refusal as `denied` and hand the error back.
pub(crate) async fn deny(
    state: &ControlState,
    device_id: Option<&str>,
    error: ApiError,
) -> ApiError {
    state.deny(device_id, error).await
}
