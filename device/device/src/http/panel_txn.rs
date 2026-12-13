//! The panel's transaction doors: the abort page and the working-transaction snapshot.
//!
//! [`panel_txn_abort`] ends a working transaction from the panel's abort page and answers HTML
//! either way; [`panel_snapshot`] is the JSON projection the panel polls. Both are loopback plus
//! this boot's panel token (or a verified C1 principal), and the router in [`crate::http`] mounts
//! them. The form decoding and the abort error page live here because no other door uses them.

use super::*;

/// The `name=value` fields of a panel form body, in order. Values are not percent-decoded: these
/// forms send a hex token and fixed words, so decoding could only change a value the endpoint
/// would refuse.
fn form_fields(body: &[u8]) -> Vec<(&str, &str)> {
    std::str::from_utf8(body)
        .unwrap_or_default()
        .split('&')
        .filter_map(|field| field.split_once('='))
        .collect()
}

/// The answer page of an abort that changed nothing: the reason, what to do next, and the way back.
fn abort_error_page(status: StatusCode, heading: &str, message: &str, next: &str) -> Response {
    (
        status,
        Html(
            panel::action_page(
                "Summrise — abort transaction",
                heading,
                message,
                Some(next),
                &[],
                None,
                &[
                    ("/console-app#activity", "Back to Activity"),
                    ("/console-app", "Open the device page"),
                ],
            )
            .into_string(),
        ),
    )
        .into_response()
}

/// `POST /api/panel/txns/:id/abort`: an explicit Owner recovery action.
///
/// It is a panel form action, so it answers pages, never JSON: the first press asks for
/// confirmation and only the form's explicit yes ends the record. The authorization audit row is
/// durable before the registry changes; if it cannot be written, the working record is untouched.
pub(super) async fn panel_txn_abort(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: Bytes,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let fields = form_fields(&body);
    let form_value = serde_json::Value::Object(
        fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), serde_json::json!(*value)))
            .collect(),
    );
    // One reading of the form for both the action and the principal binding: a duplicated
    // field collapses to the same value in both (the last one), so a proof cannot be signed
    // over one value while the action uses another.
    let form_token = form_value
        .get("panel_token")
        .and_then(serde_json::Value::as_str);
    let confirmed = form_value
        .get("confirm")
        .and_then(serde_json::Value::as_str)
        == Some("yes");
    let binding = page_api_binding_body(&method, &uri, Some(&form_value));
    let authorized = app.panel_authorized(&headers)
        || form_token.is_some_and(|presented| app.panel_token_matches(presented))
        || app.panel_principal_admitted(&headers, &binding);
    if !authorized {
        return abort_error_page(
            StatusCode::FORBIDDEN,
            "This panel is not authorized",
            "The request did not carry this boot's panel token.",
            "Reload the panel: a device restart rotates the token and the open page becomes stale.",
        );
    }
    // The token the confirmation form must carry: whichever one authorized this request.
    let presented = form_token.map(str::to_owned).unwrap_or_else(|| {
        headers
            .get(PANEL_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    });

    let id = TxnId::new(id);
    let Some(txn) = app.txns.get(&id) else {
        return abort_error_page(
            StatusCode::NOT_FOUND,
            "That transaction is not here",
            "No transaction with this id is recorded on this machine.",
            "Reload Activity to see the current record.",
        );
    };
    if !txn.is_working() {
        return abort_error_page(
            StatusCode::CONFLICT,
            "That transaction already ended",
            "It is no longer working, so there is nothing to abort.",
            "Reload Activity to see the current record.",
        );
    }
    if !confirmed {
        let purpose = txn.purpose().to_owned();
        return Html(
            panel::action_page(
                "Summrise — abort transaction",
                "Abort this transaction?",
                "This ends the working record. It does not undo work already done.",
                Some("Aborting is a declaration about the record, not an atomic rollback."),
                &[
                    ("Transaction", id.as_str().to_owned()),
                    ("Purpose", purpose),
                    ("State", "working".to_owned()),
                ],
                Some(panel::abort_confirm_form(id.as_str(), &presented)),
                &[
                    ("/console-app#activity", "Keep it running"),
                    ("/console-app", "Open the device page"),
                ],
            )
            .into_string(),
        )
        .into_response();
    }
    let goal_now = crate::txns::goal_now(&app.terminal, &txn);
    let at_ms = now_ms();
    let audit_id = app.audit.next_id();
    if !app
        .audit
        .begin(
            audit_id,
            at_ms,
            "txn.abort",
            "allow",
            crate::mcp::Arrival::Panel,
            None,
            None,
            Some(PANEL_TXN_ABORT_REASON),
            Some(id.as_str()),
            false,
        )
        .await
    {
        return abort_error_page(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The abort was not recorded",
            "The device's event log could not be written, so nothing was ended.",
            "No change was made. Reload Activity and try again.",
        );
    }

    match app.txns.end(
        &id,
        &Holder::panel(),
        TxnState::Aborted,
        Some(PANEL_TXN_ABORT_REASON),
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
                    Some("aborted"),
                    None,
                    Some(id.as_str()),
                )
                .await;
            let receipt = receipt.to_json();
            let observed = &receipt["observed"];
            Html(
                panel::action_page(
                    "Summrise — transaction aborted",
                    "Transaction aborted",
                    "The working record was ended from this machine's panel. Work already done is not undone.",
                    None,
                    &[
                        (
                            "Transaction",
                            receipt["txn"].as_str().unwrap_or_default().to_owned(),
                        ),
                        ("Outcome", "aborted".to_owned()),
                        (
                            "Reason",
                            receipt["reason"]
                                .as_str()
                                .unwrap_or(PANEL_TXN_ABORT_REASON)
                                .to_owned(),
                        ),
                        (
                            "Observed",
                            format!(
                                "{} calls · {} failures · {} refusals",
                                observed["calls"], observed["failures"], observed["refusals"]
                            ),
                        ),
                    ],
                    None,
                    &[("/console-app#activity", "Back to Activity"), ("/console-app", "Open the device page")],
                )
                .into_string(),
            )
            .into_response()
        }
        Err(error) => {
            let (status, code, heading, message, next) = match error {
                TxnError::Unknown => (
                    StatusCode::NOT_FOUND,
                    "unknown_txn",
                    "That transaction is not here",
                    "No transaction with this id is recorded on this machine.",
                    "Reload Activity to see the current record.",
                ),
                TxnError::Ended => (
                    StatusCode::CONFLICT,
                    "txn_ended",
                    "That transaction already ended",
                    "It is no longer working, so there is nothing to abort.",
                    "Reload Activity to see the current record.",
                ),
                _ => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "txn_abort_failed",
                    "The abort did not complete",
                    "The device could not end the record.",
                    "The record may still be working. Reload Activity and try again.",
                ),
            };
            app.audit
                .end(
                    audit_id,
                    at_ms,
                    false,
                    Some(code),
                    crate::mcp::Arrival::Panel,
                    None,
                    None,
                    None,
                    None,
                    Some(id.as_str()),
                )
                .await;
            abort_error_page(status, heading, message, next)
        }
    }
}

/// `GET /api/panel`: what this machine is doing, for a caller standing on it.
///
/// Loopback and this boot's panel token. The shape is deliberately small and read-only: identity, build,
/// how long it has been up, whether the console link is live, and the last few events — the questions
/// `CONTEXT.md` says only the device can answer.
pub(super) async fn panel_snapshot(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, gate::PanelRefusal> {
    gate::panel_read_gate(&app, peer, &headers)?;
    let state = app.store.load().ok();
    // The same tail `state.get` answers, and the same reading of a failure: null says the device
    // could not read its log, which is not the same claim as "nothing was recorded".
    let events = match app.store.tail_events(EVENT_TAIL) {
        Ok(events) => serde_json::json!(events),
        Err(_) => serde_json::Value::Null,
    };
    // The same tail, filtered to the structured update lifecycle: one field added beside `events`
    // so an older panel can ignore it and a reader need not parse free-text verdicts.
    let update_events = match app.store.tail_update_events("update.", EVENT_TAIL) {
        Ok(events) => serde_json::json!(events),
        Err(_) => serde_json::Value::Null,
    };
    // B1: the forward lifecycle tail shares this log and this reader. It is additive: an older
    // panel ignores the field, and `null` means the log could not be read, not "no events".
    let forward_events = match app.store.tail_events_with_prefix("forward.", EVENT_TAIL) {
        Ok(events) => serde_json::json!(events),
        Err(_) => serde_json::Value::Null,
    };
    // The local connect facts (panel-retirement G7): endpoint, token *file* and its read
    // command — the same derivations the panel facts carry, never the token itself.
    let (token_file, token_command) = panel::token_facts(&app.data.display().to_string());
    Ok(Json(serde_json::json!({
        "version": app.release.version,
        "channel": app.release.channel,
        "sha256": app.release.sha256,
        "pid": std::process::id(),
        "state": state,
        "data_dir": app.data.display().to_string(),
        "mcp_endpoint": format!("http://127.0.0.1:{}/mcp", app.port),
        "token_file": token_file,
        "token_command": token_command,
        "events": events,
        "updateEvents": update_events,
        "forwardEvents": forward_events,
        // The console link's own story. A device cannot report a failure while it is failing, so this
        // is the last attempt it knows about — and it is the one place that knows it: the panel, on the
        // machine, which is where an operator looks when the console says "offline".
        "console_attempt": crate::console::last_attempt(),
    }))
    .into_response())
}
