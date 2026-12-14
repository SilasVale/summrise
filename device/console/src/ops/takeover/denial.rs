//! The takeover refusal vocabulary: one denial, its HTTP shape and its audit line.
//!
//! A pure move from `ops/takeover.rs`: [`Denial`] names every way a takeover is
//! refused, its methods map that to a status and a code, and [`refusal`] writes
//! the audited answer. The parent aliases both for the handler.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use super::super::Viewer;

#[derive(Clone, Copy, Debug)]
pub(super) enum Denial {
    Disabled,
    NoGrant,
    NoConfirm,
    Invalid(&'static str),
    InvalidBody,
    AuditFailed,
}

impl Denial {
    fn status(self) -> StatusCode {
        match self {
            Self::Disabled => StatusCode::SERVICE_UNAVAILABLE,
            Self::AuditFailed => StatusCode::INTERNAL_SERVER_ERROR,
            Self::InvalidBody => StatusCode::BAD_REQUEST,
            Self::NoGrant | Self::NoConfirm | Self::Invalid(_) => StatusCode::FORBIDDEN,
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::Disabled => "ops_disabled",
            Self::NoGrant => "capability_refused",
            Self::NoConfirm => "confirmation_required",
            Self::Invalid(_) => "invalid_takeover",
            Self::InvalidBody => "invalid_body",
            Self::AuditFailed => "audit_unavailable",
        }
    }

    fn detail(self) -> Option<&'static str> {
        match self {
            Self::Invalid(detail) => Some(detail),
            _ => Some(self.code()),
        }
    }

    fn required(self) -> Option<&'static str> {
        match self {
            Self::NoGrant => Some(Viewer::TAKEOVER),
            _ => None,
        }
    }
}

/// Every refusal is audited, but never carries a body, a target or a lease: those are request
/// fields, and the audit line is a fact about the decision.
pub(super) async fn refusal(
    audit: &crate::audit::Audit,
    now_ms: u64,
    denial: Denial,
    actor: Option<&str>,
) -> Response {
    let mut body = json!({ "error": denial.code() });
    if let Some(grant) = denial.required() {
        body["required"] = json!(grant);
    }
    let _ = audit
        .append(&crate::audit::Entry {
            ts_ms: now_ms,
            kind: "ops_takeover_denied",
            device_id: None,
            status: denial.status().as_u16(),
            detail: denial.detail(),
            tool: None,
            txn: None,
            token_id: None,
            caller: Some(crate::audit::Caller::Client),
            machine_seq: None,
            trace: None,
            actor,
        })
        .await;
    (denial.status(), Json(body)).into_response()
}
