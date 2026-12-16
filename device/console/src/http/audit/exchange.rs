//! The console-owned journal exchange: one `tools/call` to a machine's journal, untagged first on
//! new devices and tagged with the device-scope transaction only when an older device answers
//! `txn_required`.
//!
//! Split from `http/audit.rs` (its second cut): the exchange, its request tagging and send, and
//! the transaction-failure mapping. Both the join and the journal read/day routes ask through it,
//! so `http/audit.rs` imports it back rather than owning it.

use serde_json::{json, Value};

use crate::channels::{Reply, RequestAuth, RequestError};
use crate::http::audit::LiveToolsError;
use crate::http::begin::begin_refusal;
use crate::http::{
    device_txn, forget_console_txn, operator_scope, request_arguments_mut, transaction_gone,
    AppState, TxnUnavailable,
};
use summrise_core::WORKING_TXN_ARG;

use super::journal::JournalUnreadable;

/// One console-owned journal read: untagged first on new devices, with the existing device-scope
/// tagged fallback only when an older device answers `txn_required`. Like the reads themselves, it
/// writes no audit line and no live row.
pub(super) async fn journal_exchange(
    app: &AppState,
    device_id: &str,
    mut request: Value,
) -> Result<Reply, TxnUnavailable> {
    let scope = operator_scope(device_id);
    let auth = RequestAuth::Token(&scope);
    let mut trace = app.channels.mint_trace();
    let mut answer = journal_send(app, device_id, &request, &auth, &trace).await;
    if let Ok(reply) = &answer {
        let required = begin_refusal(reply).is_some_and(|message| message.contains("txn_required"));
        if required {
            let txn = tag_journal_request(app, device_id, &mut request).await?;
            trace = app.channels.mint_trace();
            answer = journal_send(app, device_id, &request, &auth, &trace).await;
            if let Ok(reply) = &answer {
                if let Some(stale) = txn.as_deref().filter(|_| transaction_gone(reply)) {
                    forget_console_txn(app, device_id, stale).await;
                    if let Some(arguments) = request_arguments_mut(&mut request) {
                        arguments.remove(WORKING_TXN_ARG);
                    }
                    trace = app.channels.mint_trace();
                    tag_journal_request(app, device_id, &mut request).await?;
                    answer = journal_send(app, device_id, &request, &auth, &trace).await;
                }
            }
        }
    }
    answer
}

/// Attach the console's device-scope transaction for an old device's journal fallback.
///
/// Journal reads are exempt in the current policy table, so `tag_request` deliberately leaves them
/// alone. This compatibility path asks for the same cached transaction directly and keeps the stale
/// transaction retry that the normal tagged exchange uses.
async fn tag_journal_request(
    app: &AppState,
    device_id: &str,
    request: &mut Value,
) -> Result<Option<String>, TxnUnavailable> {
    let Some(arguments) = request_arguments_mut(request) else {
        return Ok(None);
    };
    let txn = device_txn(app, device_id).await?;
    if let Some(txn) = &txn {
        arguments.insert(WORKING_TXN_ARG.to_owned(), json!(txn));
    }
    Ok(txn)
}

/// Send one journal read and bound the answer like every other console call.
async fn journal_send(
    app: &AppState,
    device_id: &str,
    request: &Value,
    auth: &RequestAuth<'_>,
    trace: &str,
) -> Result<Reply, TxnUnavailable> {
    match tokio::time::timeout(
        app.mcp_timeout,
        app.channels
            .request(device_id, request.clone(), auth, trace),
    )
    .await
    {
        Err(_) => Err(TxnUnavailable::Timeout),
        Ok(Err(error)) => Err(TxnUnavailable::Link(error)),
        Ok(Ok(reply)) => Ok(reply),
    }
}

/// Map a transaction-layer failure onto the journal reads' answer.
pub(super) fn journal_txn_failure(error: TxnUnavailable) -> JournalUnreadable {
    match error {
        TxnUnavailable::Refused(response) => JournalUnreadable::Refused(response),
        TxnUnavailable::Timeout => JournalUnreadable::Transport(LiveToolsError::Timeout),
        TxnUnavailable::Link(RequestError::SendTimeout | RequestError::ReplyTimeout) => {
            JournalUnreadable::Transport(LiveToolsError::Timeout)
        }
        TxnUnavailable::Link(_) => JournalUnreadable::Transport(LiveToolsError::Unavailable),
    }
}
