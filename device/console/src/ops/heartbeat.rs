//! `POST /ops/heartbeat` — the host pushes intent into the console (source b).
//!
//! The Bearer is verified by the ops gate as an operator principal (session, Access identity or
//! trusted proxy) before this handler runs; a missing or unknown credential is a 401. This build
//! still accepts a plaintext loopback/relay hop and reports `tls_required: false`: TLS termination
//! and host-grant crypto are the M3 door. The row is scrubbed *before* it is published, carries
//! `lifecycle: reported`, and is never allowed to invent a step number.

use axum::body::Bytes;
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::super::AppState;
use super::{capability::Refusal, redact_row, Cursor, OpsFrame, Viewer};

const PHASES: &[&str] = &["planning", "running", "waiting_approval", "idle"];

/// Build one reported row from a host step. The scrubber runs here, at publish, before any viewer
/// can read it. A missing/non-numeric step is refused rather than defaulted to zero.
pub(crate) fn build_row(body: &Value, now_ms: u64, redacted: bool) -> Result<Value, &'static str> {
    let step = body
        .get("step")
        .and_then(Value::as_u64)
        .ok_or("step_required")?;
    let phase = body.get("phase").and_then(Value::as_str).unwrap_or("idle");
    if !PHASES.contains(&phase) {
        return Err("phase_invalid");
    }
    let host = body
        .get("host")
        .and_then(Value::as_str)
        .ok_or("host_required")?;
    if host.is_empty() {
        return Err("host_required");
    }
    let mut row = json!({
        "source": "agent_heartbeat",
        "lifecycle": "reported",
        "seq": step,
        "at_ms": body.get("at_ms").and_then(Value::as_u64).unwrap_or(now_ms),
        "host": host,
        "session": body.get("session").and_then(Value::as_str).unwrap_or(""),
        "phase": phase,
        "kind": "agent.step",
        "ui_card": "agent_step",
    });
    for key in [
        "goal",
        "active_tool",
        "tokens",
        "cost",
        "decision",
        "approval_request",
        "trace",
    ] {
        if let Some(value) = body.get(key) {
            row[key] = value.clone();
        }
    }
    Ok(redact_row(&row, redacted))
}

/// The buffer lock is taken inside a synchronous helper: a `MutexGuard` is not `Send`, and the
/// axum handler's future must be, so no guard may live across the audit `await` below.
fn publish(app: &AppState, row: &Value) -> (Vec<Value>, Option<String>) {
    let mut buffer = app.ops.buffer.lock().unwrap_or_else(|p| p.into_inner());
    let frames = buffer
        .push(row)
        .into_iter()
        .map(OpsFrame::into_value)
        .collect();
    let cursor = Cursor::from_row(row).map(|c| c.to_header());
    (frames, cursor)
}

pub(crate) async fn handle(
    State(app): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    body: Bytes,
) -> Response {
    if !app.ops.mode.streams_enabled() {
        return super::ops_disabled();
    }
    if !viewer.can(Viewer::HEARTBEAT) {
        return Refusal::Missing(Viewer::HEARTBEAT).into_response();
    }
    let body: Value = match serde_json::from_slice(&body) {
        Ok(body) => body,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "invalid_body"})),
            )
                .into_response()
        }
    };
    let now_ms = (app.now)();
    let row = match build_row(&body, now_ms, viewer.redacted()) {
        Ok(row) => row,
        Err(code) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": code}))).into_response()
        }
    };
    let step = row["seq"].as_u64().unwrap_or(0);
    let (frames, cursor) = publish(&app, &row);
    let _ = app
        .audit
        .append(&crate::audit::Entry {
            ts_ms: now_ms,
            kind: "ops_heartbeat",
            device_id: None,
            status: 200,
            detail: None,
            tool: None,
            txn: None,
            token_id: None,
            caller: Some(crate::audit::Caller::Client),
            machine_seq: None,
            // Attribution is the verified principal's, and the client's `trace` is not an identity:
            // it stays in the published row (the host's own step data) and never enters the audit.
            trace: None,
            actor: Some(viewer.id.as_str()),
        })
        .await;
    (
        StatusCode::OK,
        Json(json!({
            "accepted": step,
            "cursor": cursor,
            "lifecycle": "reported",
            "redacted": viewer.redacted(),
            // The bearer is now a verified operator principal, but this build still accepts a
            // plaintext loopback/relay hop. TLS and host-grant crypto are M3; never tell a client a
            // guarantee this build does not enforce.
            "tls_required": false,
            "transport": "plaintext-loopback",
            "host_grant_verified": false,
            "frames": frames,
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_step_is_scrubbed_and_keeps_reported_lifecycle() {
        let body = json!({
            "host": "10.10.61.83", "session": "s1", "step": 12,
            "phase": "waiting_approval", "goal": "ship", "active_tool": "srm_secret",
            "trace": "call-1", "at_ms": 99
        });
        let row = build_row(&body, 1_000, true).unwrap();
        assert_eq!(row["source"], "agent_heartbeat");
        assert_eq!(row["lifecycle"], "reported");
        assert_eq!(row["seq"], 12);
        assert_eq!(row["active_tool"], "***");
        assert_eq!(row["goal"], "ship");
        assert!(row["redacted"].as_array().is_some_and(|a| !a.is_empty()));
    }

    #[test]
    fn missing_step_and_unknown_phase_are_refused_not_invented() {
        let base = json!({"host":"h","phase":"running"});
        assert_eq!(build_row(&base, 1_000, true), Err("step_required"));
        let mut bad = base;
        bad["step"] = json!(1);
        bad["phase"] = json!("unknown");
        assert_eq!(build_row(&bad, 1_000, true), Err("phase_invalid"));
    }
}
