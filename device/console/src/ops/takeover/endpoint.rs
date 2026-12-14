//! The takeover endpoint: validate one request, audit the decision, read the receipt back.
//!
//! A pure move from `ops/takeover.rs`: [`answer`] is the decision and receipt
//! logic, and [`handle`] is the axum entry that resolves the request context.
//! The parent re-exports both so `ops::takeover::handle` keeps its path.

use axum::body::Bytes;
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::http::AppState;

use super::super::capability::authorize_action;
use super::super::{Actor, OpsMode, Viewer};
use super::denial::{refusal, Denial};
use super::params::{MAX_LEASE_MS, MAX_TARGET_LEN};
use super::{parse_body, TakeoverParams};

/// Pure apart from the audit file: everything the receipt says is either a validated parameter or
/// a line that was actually read back from `audit.jsonl`.
#[allow(clippy::too_many_arguments)] // the audit, the decision inputs, the correlation id and the actor
pub(crate) async fn answer(
    audit: &crate::audit::Audit,
    now_ms: u64,
    mode: OpsMode,
    viewer: &Viewer,
    params: &TakeoverParams,
    trace: &str,
    known_target: bool,
    actor: Option<&str>,
) -> Response {
    let target = params.target.as_deref().filter(|value| {
        !value.is_empty() && value.len() <= MAX_TARGET_LEN && !value.chars().any(char::is_control)
    });
    let lease_ms = params
        .lease_ms
        .filter(|value| *value >= 1 && *value <= MAX_LEASE_MS);
    let denial = if mode != OpsMode::Local {
        Some(Denial::Disabled)
    } else if authorize_action(viewer, Viewer::TAKEOVER).is_err() {
        Some(Denial::NoGrant)
    } else if params.confirm != Some(true) {
        Some(Denial::NoConfirm)
    } else if target.is_none() || lease_ms.is_none() {
        Some(Denial::Invalid("invalid_takeover"))
    } else if !known_target {
        // A well-formed id that names no registered device is refused here, before it can be
        // written into the audit file as a fact about a device that does not exist.
        Some(Denial::Invalid("unknown_target"))
    } else {
        None
    };
    if let Some(denial) = denial {
        return refusal(audit, now_ms, denial, actor).await;
    }

    let appended = audit
        .append(&crate::audit::Entry {
            ts_ms: now_ms,
            kind: "ops_takeover",
            device_id: target,
            status: 200,
            detail: Some("takeover_recorded"),
            tool: None,
            txn: None,
            token_id: None,
            caller: Some(crate::audit::Caller::Client),
            machine_seq: None,
            trace: Some(trace),
            actor,
        })
        .await;
    if !appended {
        return refusal(audit, now_ms, Denial::AuditFailed, actor).await;
    }
    let recorded = audit
        .newest(16)
        .await
        .into_iter()
        .find(|line: &Value| line["kind"] == "ops_takeover" && line["trace"] == trace);
    match recorded {
        Some(line) => (
            StatusCode::OK,
            Json(json!({
                "receipt": {
                    "kind": "ops_takeover",
                    "trace": trace,
                    "ts_ms": now_ms,
                    "status": 200,
                    "device_id": target,
                    "audited": true,
                    "recorded": line,
                },
                "viewer": viewer.id,
                "lease_ms": lease_ms,
                "ownership": "requested",
                "device_ack": "pending",
            })),
        )
            .into_response(),
        None => refusal(audit, now_ms, Denial::AuditFailed, actor).await,
    }
}

pub(crate) async fn handle(
    State(app): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Extension(actor): Extension<Actor>,
    body: Bytes,
) -> Response {
    let now_ms = (app.now)();
    let Some(params) = parse_body(&body) else {
        return refusal(&app.audit, now_ms, Denial::InvalidBody, actor.as_deref()).await;
    };
    // `target` is a device id, so it must name a device this console knows. A poisoned registry
    // admits nothing: an unknown target is a refusal, never an unchecked audit row.
    let known_target = params.target.as_deref().is_some_and(|target| {
        app.devices
            .lock()
            .map(|devices| devices.contains(target))
            .unwrap_or(false)
    });
    // A fresh correlation id per request: the receipt's `trace` points at one real audit line,
    // even when the console clock is fixed or two operators take over in the same millisecond.
    let trace = format!(
        "ops-takeover-{}",
        crate::hex::encode(&crate::auth::random_32())
    );
    answer(
        &app.audit,
        now_ms,
        app.ops.mode,
        &viewer,
        &params,
        &trace,
        known_target,
        actor.as_deref(),
    )
    .await
}
