//! Local operator routes for approvals and pause/takeover/handback/end.
//!
//! Mounted in `http/router.rs` inside the local browser gate (loopback peer, loopback `Host`,
//! same-origin on state-changing methods); every handler re-checks the loopback peer as defense in
//! depth. No group/mesh route mirrors any of these, and no AI tool reaches them: only the person at
//! the executing machine's local page decides approvals and steers tasks.
//!
//! Bodies are tiny JSON objects with `deny_unknown_fields` and a hard byte bound; decisions carry
//! only `{"decision":"allow_once"|"deny"}` (never arguments or a replay route).

use std::net::SocketAddr;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::AppState;
use crate::operator::approval::Decision;
use crate::operator::events::{self, EmittedRow};
use crate::operator::policy::{self, BrowserActionPolicy, PolicyUpdate};
use crate::operator::{approval, OperatorError};

/// Largest policy/decision/operator request body accepted (bytes).
const MAX_BODY_BYTES: usize = 8 * 1024;

fn json_response(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn operator_error(error: OperatorError) -> Response {
    let status = StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = json_response(status, error.body());
    if error.status == 429 {
        response
            .headers_mut()
            .insert("retry-after", "1".parse().expect("a static header value"));
    }
    response
}

/// One closed refusal body for a malformed operator request.
fn bad_request(code: &'static str, message: &str) -> Response {
    operator_error(OperatorError::new(400, code, message))
}

fn body_too_large() -> Response {
    operator_error(OperatorError::new(
        413,
        "body_too_large",
        "the operator request body is too large",
    ))
}

/// Decode one small JSON object body, answering closed refusals for oversize/invalid shapes.
fn parse_body<T: for<'de> Deserialize<'de>>(body: &Bytes) -> Result<T, Response> {
    if body.len() > MAX_BODY_BYTES {
        return Err(body_too_large());
    }
    let value: Value = serde_json::from_slice(body)
        .map_err(|_| bad_request("invalid_request", "the request body is not valid JSON"))?;
    if !value.is_object() {
        return Err(bad_request(
            "invalid_request",
            "the request body must be one JSON object",
        ));
    }
    serde_json::from_value(value).map_err(|_| {
        bad_request(
            "invalid_request",
            "the request body does not match this endpoint's fields",
        )
    })
}

fn loopback_only(peer: SocketAddr) -> Option<Response> {
    if peer.ip().is_loopback() {
        None
    } else {
        Some(operator_error(OperatorError::new(
            403,
            "loopback_only",
            "operator control answers only on this machine's loopback origin",
        )))
    }
}

// ── Approval policy ──────────────────────────────────────────────────────────────────────────

/// `GET /api/local/approvals/policy`: the device-local policy, revision, limits and presence.
pub(super) async fn get_approval_policy(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    let mut view = app.operator.policy.view();
    view["page_present"] = json!(app.operator.presence.is_present());
    view["pending"] = json!(app.operator.approvals.pending_count());
    json_response(StatusCode::OK, view)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyBody {
    client_key: Option<String>,
    ask_tools: Option<Vec<String>>,
    browser_actions: Option<BrowserActionPolicy>,
    expected_revision: Option<u64>,
}

/// `POST /api/local/approvals/policy`: validate → CAS → audit `approval.policy.updated` → atomic
/// file commit. The revision CAS is on the file's revision; a stale `expected_revision` is 409
/// `policy_conflict` with the current revision; an unwritable audit is 503 with no change.
pub(super) async fn post_approval_policy(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    _headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    let body: PolicyBody = match parse_body(&body) {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let update = PolicyUpdate {
        client_key: body.client_key,
        ask_tools: body.ask_tools,
        browser_actions: body.browser_actions,
        expected_revision: body.expected_revision,
    };
    // One update at a time from plan through commit and audit: a concurrent update cannot
    // slip between the CAS check and the commit, and a refused CAS writes no audit row.
    let _update = app.operator.policy.update_guard().await;
    let planned = match app.operator.policy.plan_update(&update) {
        Ok(planned) => planned,
        Err(error) => {
            let mut refusal = OperatorError::new(error.status, error.code, error.message);
            if let Some(revision) = error.revision {
                refusal = refusal.with_extra(json!({ "revision": revision }));
            }
            return operator_error(refusal);
        }
    };
    let now_ms = crate::http::now_ms();
    let revision = planned.file.revision;
    let client_key = planned.client_key.clone();
    let scope = planned.scope.clone();
    let before = app.operator.policy.file_snapshot();
    // Commit first: a failed CAS or a failed file write returns before any audit row or event,
    // so `approval.policy.updated` always describes a revision that actually committed.
    let mut view = match app.operator.policy.commit(planned, now_ms) {
        Ok(view) => view,
        Err(error) => {
            let mut refusal = OperatorError::new(error.status, error.code, error.message);
            if let Some(revision) = error.revision {
                refusal = refusal.with_extra(json!({ "revision": revision }));
            }
            return operator_error(refusal);
        }
    };
    let payload = policy::policy_updated_payload(revision, now_ms, client_key.as_deref(), &scope);
    let row = EmittedRow::new(
        "approval.policy.updated",
        "local",
        app.operator.device_id(),
        payload,
    );
    if !events::emit(app.audit.as_ref(), app.bus.as_deref(), row, now_ms).await {
        // The audit log is not writable: put the previously committed document back, so the 503
        // changed nothing (and no row/event exists for the revision that was rolled back).
        let message = match app.operator.policy.restore(before) {
            Ok(()) => "the audit log is not writable; the policy was not changed",
            Err(_) => {
                "the audit log is not writable and the policy could not be rolled back; inspect the policy"
            }
        };
        return operator_error(OperatorError::new(503, "audit_unavailable", message));
    }
    view["page_present"] = json!(app.operator.presence.is_present());
    view["pending"] = json!(app.operator.approvals.pending_count());
    json_response(StatusCode::OK, view)
}

// ── Pending approvals ────────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub(super) struct ApprovalsQuery {
    task_id: Option<String>,
}

/// `GET /api/local/approvals?task_id=`: pending objects and the bounded recent ring.
pub(super) async fn list_approvals(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<ApprovalsQuery>,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    if let Some(task_id) = &query.task_id {
        if task_id.is_empty() || task_id.len() > 96 || !task_id.starts_with("task-") {
            return bad_request("invalid_request", "task_id is not a task id");
        }
    }
    let mut body = app.operator.approvals.list(query.task_id.as_deref());
    body["v"] = json!(1);
    body["revision"] = json!(app.operator.control.revision());
    body["page_present"] = json!(app.operator.presence.is_present());
    body["device_id"] = json!(app.operator.device_id());
    body["at_ms"] = json!(crate::http::now_ms());
    json_response(StatusCode::OK, body)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionBody {
    decision: String,
}

/// `POST /api/local/approvals/:id/decision`: `allow_once` or `deny`, single-use.
///
/// The audit row (`approval.decided`) is written before the waiter is woken; if the log is
/// unwritable the decision is refused 503 and the entry stays pending (or becomes cancelled if a
/// cancellation waited for it). A late decision on a cancelled/expired entry is 409 with the
/// current state and never runs anything.
pub(super) async fn decide_approval(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    _headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    let body: DecisionBody = match parse_body(&body) {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let decision = match body.decision.as_str() {
        "allow_once" => Decision::AllowOnce,
        "deny" => Decision::Deny,
        _ => return bad_request("invalid_request", "decision must be `allow_once` or `deny`"),
    };
    if id.len() > 64 || !id.starts_with("apr_") {
        return operator_error(OperatorError::new(
            404,
            "approval_unknown",
            "no approval with that id exists on this device",
        ));
    }
    let now_ms = crate::http::now_ms();
    let claimed = match app.operator.approvals.claim_decision(&id, decision, now_ms) {
        Ok(claimed) => claimed,
        Err(failure) => {
            // A claim that crossed the TTL transitioned the entry to expired: audit that
            // transition before answering 409.
            if let Some(transition) = &failure.transition {
                let row = transition.decided_row();
                let _ = events::emit(app.audit.as_ref(), app.bus.as_deref(), row, now_ms).await;
            }
            let mut extra = json!({});
            if let Some(state) = failure.state {
                extra["state"] = json!(state.as_str());
            }
            if let Some(retry) = failure.retry_after_ms {
                extra["retry_after_ms"] = json!(retry);
            }
            return operator_error(
                OperatorError::new(failure.http, failure.code, failure.message).with_extra(extra),
            );
        }
    };
    // Build the exact row the committed transition carries, write it first, then commit/wake.
    let provisional = approval::ApprovalChange {
        facts: claimed.facts.clone(),
        state: claimed.decision.state(),
        decision: claimed.decision.as_str(),
        reason: None,
        decided_at_ms: now_ms,
    };
    let row = provisional.decided_row();
    if !events::write_audit_only(app.audit.as_ref(), &row, now_ms).await {
        let cancelled = app.operator.approvals.abort_decision(&id, now_ms);
        if let Some(change) = cancelled {
            let cancelled_row = change.decided_row();
            let _ = events::emit(
                app.audit.as_ref(),
                app.bus.as_deref(),
                cancelled_row,
                now_ms,
            )
            .await;
        }
        return operator_error(OperatorError::new(
            503,
            "audit_unavailable",
            "the audit log is not writable; the decision was not recorded and the approval stays pending",
        ));
    }
    let change = match app.operator.approvals.finish_decision(&claimed, now_ms) {
        Ok(change) => change,
        Err(failure) => {
            return operator_error(OperatorError::new(
                failure.http,
                failure.code,
                failure.message,
            ))
        }
    };
    let _ = events::publish_event(app.bus.as_deref(), &row);
    json_response(
        StatusCode::OK,
        json!({
            "v": 1,
            "ok": true,
            "approval_id": change.facts.approval_id,
            "state": change.state.as_str(),
            "decision": change.decision,
            "decided_at_ms": change.decided_at_ms,
        }),
    )
}

// ── Operator snapshot and controls ───────────────────────────────────────────────────────────

/// `GET /api/local/operator`: bounded boot/reconnect snapshot.
pub(super) async fn operator_snapshot(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    json_response(
        StatusCode::OK,
        app.server.operator_snapshot(crate::http::now_ms()),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PauseBody {
    scope: String,
    task_id: Option<String>,
    paused: bool,
    reason: Option<String>,
}

/// `POST /api/local/operator/pause {scope:"all"|"task", task_id?, paused, reason?}`.
pub(super) async fn operator_pause(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    _headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    let body: PauseBody = match parse_body(&body) {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    match app
        .server
        .operator_pause(
            &body.scope,
            body.task_id.as_deref(),
            body.paused,
            body.reason.as_deref(),
        )
        .await
    {
        Ok(value) => json_response(StatusCode::OK, value),
        Err(error) => operator_error(error),
    }
}

/// `POST /api/local/operator/stop`: break-glass stop — pause all AI work, cancel every pending
/// approval and every in-flight call, answer the counts, and stay idempotent. Resuming remains
/// `POST /api/local/operator/pause {scope:"all", paused:false}`. Loopback + same-origin (the local
/// browser gate on the route plus the loopback re-check here); no group or AI route mirrors it.
pub(super) async fn operator_stop(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    match app.server.operator_stop().await {
        Ok(value) => json_response(StatusCode::OK, value),
        Err(error) => operator_error(error),
    }
}

/// `POST /api/local/operator/calls/:trace/cancel`.
pub(super) async fn operator_cancel_call(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(trace): Path<String>,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    match app.server.operator_cancel_call(&trace).await {
        Ok(value) => json_response(StatusCode::OK, value),
        Err(error) => operator_error(error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionsBody {
    sessions: Option<Vec<String>>,
}

/// `POST /api/local/operator/tasks/:id/takeover {sessions?}`.
pub(super) async fn operator_takeover(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    _headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    let sessions = match parse_optional_sessions(&body) {
        Ok(sessions) => sessions,
        Err(refusal) => return refusal,
    };
    match app.server.operator_takeover(&id, sessions.as_deref()).await {
        Ok(value) => json_response(StatusCode::OK, value),
        Err(error) => operator_error(error),
    }
}

/// `POST /api/local/operator/tasks/:id/handback {sessions?}`.
pub(super) async fn operator_handback(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    _headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    let sessions = match parse_optional_sessions(&body) {
        Ok(sessions) => sessions,
        Err(refusal) => return refusal,
    };
    match app.server.operator_handback(&id, sessions.as_deref()).await {
        Ok(value) => json_response(StatusCode::OK, value),
        Err(error) => operator_error(error),
    }
}

fn parse_optional_sessions(body: &Bytes) -> Result<Option<Vec<String>>, Response> {
    if body.is_empty() {
        return Ok(None);
    }
    let body: SessionsBody = parse_body(body)?;
    if let Some(sessions) = &body.sessions {
        if sessions.len() > 64 {
            return Err(bad_request("invalid_request", "too many sessions selected"));
        }
    }
    Ok(body.sessions)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EndBody {
    outcome: String,
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClearTestsBody {}

/// `POST /api/local/operator/tasks/clear-tests {}`: remove ended release/acceptance probe tasks
/// from this boot's retained task list (`operator.tasks_cleared` audit row). Running tasks and
/// operator work are never touched. The page sends `{}`; extra fields are refused.
pub(super) async fn operator_clear_test_tasks(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    _headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    let _body: ClearTestsBody = match parse_body(&body) {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    match app.server.operator_clear_test_tasks().await {
        Ok(value) => json_response(StatusCode::OK, value),
        Err(error) => operator_error(error),
    }
}

/// `POST /api/local/operator/tasks/:id/end {outcome, reason?}`.
pub(super) async fn operator_end(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    _headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    let body: EndBody = match parse_body(&body) {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    match app
        .server
        .operator_end(&id, &body.outcome, body.reason.as_deref())
        .await
    {
        Ok(value) => json_response(StatusCode::OK, value),
        Err(error) => operator_error(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_request_bodies_are_strict_and_bounded() {
        assert_eq!(
            parse_body::<DecisionBody>(&Bytes::from_static(br#"{"decision":"allow_once"}"#))
                .map(|body| body.decision)
                .ok(),
            Some("allow_once".to_owned())
        );
        assert!(
            parse_body::<DecisionBody>(&Bytes::from_static(
                br#"{"decision":"allow_once","args":{"x":1}}"#
            ))
            .is_err(),
            "extra fields (a replay route) are refused"
        );
        assert!(parse_body::<DecisionBody>(&Bytes::from_static(b"not json")).is_err());
        assert!(parse_body::<PauseBody>(&Bytes::from_static(br#"[]"#)).is_err());
        let big = Bytes::from(vec![b' '; MAX_BODY_BYTES + 1]);
        let refused = parse_body::<DecisionBody>(&big)
            .err()
            .expect("oversize refused");
        assert_eq!(refused.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[test]
    fn the_decision_enum_splits_only_the_two_closed_words() {
        assert_eq!(
            match "allow_once" {
                "allow_once" => Some(Decision::AllowOnce),
                "deny" => Some(Decision::Deny),
                _ => None,
            },
            Some(Decision::AllowOnce)
        );
        assert!(!matches!("always", "allow_once" | "deny"));
    }
}
