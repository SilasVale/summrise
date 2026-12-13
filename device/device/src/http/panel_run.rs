//! The panel's run, transaction and session doors: one run's facts, the working transactions, and
//! ending a session's record.
//!
//! Each door is loopback plus this boot's panel token (or a verified C1 principal); the router in
//! [`crate::http`] mounts them. Session evidence ([`crate::http::panel_session_known`]) and the
//! unwritable-audit refusal ([`crate::http::panel_not_audited`]) stay beside the other panel routes
//! because non-run doors answer them too.

use super::*;

/// `GET /api/runs/:id`: one run's record, for the transcript's click-to-expand.
///
/// Loopback and this boot's panel token: the record carries the full command line, which is more
/// than the journal's capped summary, so it must not be readable by a page that lacks the token.
pub(super) async fn panel_run(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
    let runs = crate::capabilities::runs::Runs::new(&app.data, &app.data.join("workspace"));
    match runs.get(&id) {
        Ok(record) => Json(serde_json::json!({ "ok": true, "run": record })).into_response(),
        Err(crate::capabilities::runs::RunsError::UnknownRun) => {
            error_response(StatusCode::NOT_FOUND, "unknown_run", None)
        }
        Err(_) => error_response(StatusCode::INTERNAL_SERVER_ERROR, "run_unreadable", None),
    }
}

/// `GET /api/panel/txns`: every working transaction, including one whose `txn.begin` row has
/// rotated out of the bounded audit tail. Loopback and this boot's panel token, because purposes,
/// sessions and authors are operator details; public health carries only the used/max counts.
pub(super) async fn panel_txns(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    if !app.panel_authorized(&headers) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);
    Json(serde_json::json!({
        "txns_working": app.txns.working_count(),
        "txns_max": MAX_OPEN_TXNS,
        "txns": txn_facts(&app, None, now_ms),
    }))
    .into_response()
}

/// `POST /api/panel/session/:id/end`: commit the Session's working record, leaving Terminal and
/// Browser resources alive. The authorization audit row is durable before the registry changes.
pub(super) async fn panel_session_end(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !peer.ip().is_loopback() || !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    if !panel_session_known(&app, &id) {
        return error_response(StatusCode::NOT_FOUND, "unknown_session", None);
    }
    // A `work-` id resolves through the recorded work session; every other id keeps the terminal
    // session path. Neither falls back to a different record.
    let txn_id = match work_session_id(&id) {
        Some(work) => app.txns.working_on_work(&work),
        None => app.txns.working_on(&SessionRef::new(id.as_str())),
    };
    let Some(txn_id) = txn_id else {
        return error_response(StatusCode::CONFLICT, "no_working_session", None);
    };
    let Some(txn) = app.txns.get(&txn_id) else {
        return error_response(StatusCode::CONFLICT, "no_working_session", None);
    };
    let goal_now = crate::txns::goal_now(&app.terminal, &txn);
    let at_ms = now_ms();
    let audit_id = app.audit.next_id();
    let args = format!("purpose={}", txn.purpose());
    if !app
        .audit
        .begin(
            audit_id,
            at_ms,
            "txn.commit",
            "allow",
            crate::mcp::Arrival::Panel,
            None,
            None,
            Some(&args),
            Some(txn_id.as_str()),
            false,
        )
        .await
    {
        return panel_not_audited();
    }
    match app.txns.end(
        &txn_id,
        &Holder::panel(),
        TxnState::Committed,
        None,
        goal_now,
        at_ms,
    ) {
        Ok(receipt) => {
            app.audit
                .end(
                    audit_id,
                    at_ms,
                    true,
                    None,
                    crate::mcp::Arrival::Panel,
                    None,
                    None,
                    Some("committed"),
                    None,
                    Some(txn_id.as_str()),
                )
                .await;
            Json(receipt.to_json()).into_response()
        }
        Err(_) => {
            app.audit
                .end(
                    audit_id,
                    at_ms,
                    false,
                    Some("no_working_session"),
                    crate::mcp::Arrival::Panel,
                    None,
                    None,
                    None,
                    None,
                    Some(txn_id.as_str()),
                )
                .await;
            error_response(StatusCode::CONFLICT, "no_working_session", None)
        }
    }
}
