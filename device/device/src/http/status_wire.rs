//! The loopback surface's wire shapes and its one error body.
//!
//! [`Health`], [`Status`] and the authorization DTOs are the documents the loopback routes
//! answer, and [`error_response`] renders the one error shape every refusal shares. The
//! handlers that build them stay in [`crate::http`].

use super::*;

/// The health document: the one answer that needs no token.
#[derive(Serialize)]
pub(super) struct Health {
    pub(super) status: &'static str,
    pub(super) version: String,
    pub(super) channel: String,
    pub(super) pid: u32,
    /// This process's resolved role (`node` or `hub`): the deployment and the page read it.
    pub(super) role: &'static str,
    /// The listener's scope: always `local` on the local entry.
    pub(super) scope: &'static str,
    /// Count-only capacity: purposes, sessions and authors are not public health data.
    pub(super) txns_working: usize,
    pub(super) txns_max: usize,
    /// The browse broker's mode and health. An unreachable broker is reported as `unavailable`
    /// here; it never changes this endpoint's status or the fields above.
    pub(super) browse: crate::capabilities::browser::BrowseHealth,
}

/// `GET /api/status`: the lifecycle facts the desktop tray's 30 s poll parses.
#[derive(Serialize)]
pub(super) struct Status {
    pub(super) status: &'static str,
    pub(super) version: String,
    pub(super) channel: String,
    pub(super) pid: u32,
    /// This process's resolved role (`node` or `hub`).
    pub(super) role: &'static str,
    /// The listener's scope: always `local` on the local entry.
    pub(super) scope: &'static str,
    /// The same release under the name the tray's policy reads (`release`, the legacy body's key).
    pub(super) release: String,
    /// Seconds since the start recorded in `state.json`, or `null` when that stamp is not a time.
    pub(super) uptime_secs: Option<u64>,
    /// Rows the state document carries that are not `reaped` or `closed`.
    pub(super) live_sessions: usize,
    /// Count-only capacity, with no transaction declaration or attribution.
    pub(super) txns_working: usize,
    pub(super) txns_max: usize,
}

/// `GET /health` on the local entry: the page-compatible health shape with the local scope.
///
/// The hub entry has its own `/health` (the hub role's entry door); the local entry answers the
/// same page shape with `role`/`scope: "local"` so the page reads one document on either origin.
#[derive(Serialize)]
pub(super) struct LocalHealth {
    pub(super) status: &'static str,
    pub(super) version: String,
    pub(super) role: &'static str,
    pub(super) scope: &'static str,
    pub(super) uptime_s: u64,
    /// No fleet exists on a local entry; the page draws no machine from this document.
    pub(super) devices: usize,
}

/// The degraded health answer: the process serves, but it is not ready to do its job.
///
/// `reason` always starts with the subsystem that failed (`state: …`), so a prober can branch on the
/// prefix and an operator reads the concrete error rather than a generic "unhealthy".
#[derive(Serialize)]
pub(super) struct DegradedHealth {
    pub(super) status: &'static str,
    pub(super) reason: String,
}

/// The one error shape the surface has; `detail` is for a human, `error` for a client.
#[derive(Serialize)]
pub(super) struct ErrorBody {
    pub(super) error: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) detail: Option<String>,
}

/// `POST /helper`: the per-user helper says where it listens.
///
/// The body is the helper's port and pid; the token is the one this boot wrote to `ProgramData`, so
/// the only caller that can register is the process running in the logged-in user's session. A
/// registration is not authority: it lets the device *ask* the helper to launch a browser, and the
/// helper still decides what it will do.
#[derive(serde::Deserialize)]
pub(super) struct HelperRegistration {
    pub(super) port: u16,
    /// The helper process that registered; the host facts report it and resolve its session.
    pub(super) pid: u32,
}

pub(super) fn unauthorized() -> Response {
    error_response(StatusCode::UNAUTHORIZED, "unauthorized", None)
}

pub(super) fn error_response(
    status: StatusCode,
    error: &'static str,
    detail: Option<String>,
) -> Response {
    (status, Json(ErrorBody { error, detail })).into_response()
}

/// An error body whose sentence is owned: enrollment refusals are `EnrollError`'s Display, and the
/// panel shows that sentence rather than a second text.
#[allow(dead_code)]
pub(super) fn sentence_response(status: StatusCode, sentence: &str) -> Response {
    (status, Json(serde_json::json!({ "error": sentence }))).into_response()
}

/// The decision request, as it arrives on the wire.
///
/// The body names a tool and nothing else. Identity (`Owner`), transport (`Loopback`), the
/// destructive bit and the clock are established by the device, not by the caller (fix design F7):
/// a request that tries to carry them is not a request this device understands, and serde refuses it
/// rather than silently ignoring the spoofed fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AuthorizeRequest {
    pub(super) tool: String,
}

/// The wire form of a [`Decision`]; `core`'s types stay serde-free.
#[derive(Serialize)]
#[serde(tag = "decision", rename_all = "lowercase")]
pub(super) enum DecisionDto {
    Allow,
    Ask { prompt: String },
    Deny { reason: DenyReasonDto },
}

#[derive(Serialize)]
pub(super) struct DenyReasonDto {
    /// A stable, renderable value — the console does not match English to find out why.
    pub(super) kind: &'static str,
    /// The sentence `core` wrote, for a human reading the response.
    pub(super) detail: String,
}

impl From<Decision> for DecisionDto {
    fn from(decision: Decision) -> Self {
        match decision {
            Decision::Allow => DecisionDto::Allow,
            Decision::Ask { prompt } => DecisionDto::Ask { prompt },
            Decision::Deny { reason } => {
                let kind = match &reason {
                    DenyReason::Anonymous => "anonymous",
                    DenyReason::NoGrant => "no_grant",
                    DenyReason::GrantExpired { .. } => "grant_expired",
                    DenyReason::ToolNotCovered { .. } => "tool_not_covered",
                    DenyReason::DefaultDeny => "default_deny",
                };
                DecisionDto::Deny {
                    reason: DenyReasonDto {
                        kind,
                        detail: reason.to_string(),
                    },
                }
            }
        }
    }
}
