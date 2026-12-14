//! The panel's call admission: opening one audited panel-owned transaction per operation.
//!
//! [`panel_call_begin`] admits the call and [`panel_transaction`] resolves the session it runs
//! under; [`panel_call_end`] (beside the other panel routes) closes the record. The journal
//! pair's publisher and the unwritable-audit refusal live here beside the admission; the
//! shared type ([`crate::http::PanelCall`]) stays in [`crate::http`] because every panel door
//! uses it, and the test-only pause hook lives here
//! with the admission it pauses.

use super::*;

pub(super) async fn panel_call_begin<'a>(
    app: &'a AppState,
    tool: &'static str,
    session: Option<&terminal::SessionId>,
) -> Result<PanelCall<'a>, PanelCallError> {
    let id = app.audit.next_id();
    let mut call = PanelCall {
        id,
        trace: format!("call-{id}"),
        tool,
        txn: None,
        owns_txn: false,
        app,
        reserved: false,
        started: false,
        outcome: None,
    };
    if let Some(session) = session {
        match panel_transaction(app, session) {
            Ok(txn) => {
                call.txn = Some(txn.id);
                call.owns_txn = txn.owned;
                call.reserved = true;
            }
            Err(error) => {
                let error = match error {
                    crate::txns::PanelAdmissionError::SessionMissing => {
                        PanelCallError::SessionMissing(session.as_str().to_owned())
                    }
                    crate::txns::PanelAdmissionError::Txn(error) => PanelCallError::Txn(error),
                };
                // Refusal does not dispatch. Like the MCP denial path, an unwritable denial
                // cannot turn this typed refusal into an allow or a synthetic working record.
                if app
                    .audit
                    .begin(
                        id,
                        now_ms(),
                        tool,
                        "deny",
                        crate::mcp::Arrival::Panel,
                        None,
                        None,
                        Some(error.code()),
                        None,
                        false,
                    )
                    .await
                {
                    app.audit
                        .end(
                            id,
                            now_ms(),
                            false,
                            Some("refused"),
                            crate::mcp::Arrival::Panel,
                            None,
                            None,
                            None,
                            None,
                            None,
                        )
                        .await;
                }
                publish_panel_call(
                    app,
                    "call.denied",
                    &call.trace,
                    serde_json::json!({"tool":tool,"door":"panel","ok":false,"reason":error.code(),"txn":null}),
                );
                return Err(error);
            }
        }
    }
    if !app
        .audit
        .begin(
            id,
            now_ms(),
            tool,
            "allow",
            crate::mcp::Arrival::Panel,
            None,
            None,
            None,
            call.txn.as_ref().map(TxnId::as_str),
            tool == "terminal.create",
        )
        .await
    {
        if let Some(txn) = &call.txn {
            app.txns.touch(txn, now_ms());
            app.txns.record_refusal(txn);
        }
        let _ = call.release(Some("the panel's authorization line could not be written"));
        publish_panel_call(
            app,
            "call.denied",
            &call.trace,
            serde_json::json!({"tool":tool,"door":"panel","ok":false,"reason":"audit_unwritable","txn":call.txn.as_ref().map(TxnId::as_str)}),
        );
        return Err(PanelCallError::AuditUnwritable);
    }
    if let Some(txn) = &call.txn {
        app.txns.touch(txn, now_ms());
        app.txns.record_call(txn);
    }
    call.started = true;
    publish_panel_call(
        app,
        "call.started",
        &call.trace,
        serde_json::json!({"tool":tool,"door":"panel","txn":call.txn.as_ref().map(TxnId::as_str)}),
    );
    #[cfg(all(test, unix))]
    panel_test_checkpoint(&call, "dispatch", None).await;
    Ok(call)
}

/// The authoritative registry owns both origin and reservation; no unlocked lookup can race the
/// last participant's ending. This checkpoint precedes that authoritative admission in tests.
pub(crate) fn panel_transaction(
    app: &AppState,
    session: &terminal::SessionId,
) -> Result<crate::txns::PanelTxn, crate::txns::PanelAdmissionError> {
    #[cfg(test)]
    after_panel_begin_check();
    app.txns.admit_panel(&app.terminal, session, now_ms())
}

#[cfg(test)]
thread_local! {
    pub(crate) static AFTER_PANEL_BEGIN_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn after_panel_begin_check() {
    AFTER_PANEL_BEGIN_CHECK.with(|hook| {
        let pause = hook.borrow_mut().take();
        if let Some(pause) = pause {
            pause();
        }
    });
}

/// Publish one half of a panel call's journal pair, when this process has a journal.
pub(super) fn publish_panel_call(
    app: &AppState,
    kind: &str,
    trace: &str,
    payload: serde_json::Value,
) {
    if let Some(bus) = &app.bus {
        let _ = bus.publish_traced(
            summrise_bus::Plane::Control,
            kind,
            None,
            Some(trace),
            payload,
        );
    }
}

/// What a panel handler answers when its own audit line cannot be written: the operation did not
/// run, and the refusal says why without pretending the device is broken.
pub(super) fn panel_not_audited() -> Response {
    error_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        "audit_unwritable",
        Some(
            "the device's event log could not be written, so the operation was not run".to_owned(),
        ),
    )
}
