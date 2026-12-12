//! The console's own transactions: the book that keeps one working record per device and one per
//! session, the begin/commit/forget lifecycle, and the terminal close path that ends a session's
//! record.
//!
//! Split from `http.rs` as one contiguous cluster (the transaction book behind terminal sessions):
//! `terminal.create` mints the session, `txn.begin` binds a record to it, every session call rides
//! that record, and `terminal.close` ends it. The parent still owns the request-tagging entry
//! points (`tag_request`, `exchange_tagged`) and the implicit one-shot; this module owns the book
//! and the exchanges that keep it honest.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::channels::{Answered, Reply, RequestAuth, RequestError};

use super::{
    lock, operator_scope, short_device_id, tool_result, tool_text, ApiError, AppState, OneShot,
};

/// How long the console's own transaction may sit unused before the next call ends it.
///
/// The console keeps **one** device-scope transaction per machine and **one** session-bound
/// transaction per session a person is using. A person who comes back after this gap starts a new
/// record rather than extending one whose calls are already a closed stretch of work: the receipt is
/// written by the next call that proves the gap. A console that never calls again leaves its record
/// open, and both surfaces say "no end recorded" — the console never invents an ending.
const CONSOLE_TXN_IDLE_MS: u64 = 15 * 60 * 1000;

/// What a device has said about the transaction tools. A device absent from the book is "not asked".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TxnSupport {
    /// The device answered `txn.begin` with an id: it has the tools.
    Present,
    /// The device answered as a build that does not offer them: no tag is sent to it again.
    Absent,
}

/// One transaction the console holds open, and when it was last used.
#[derive(Clone, Debug)]
struct OpenTxn {
    id: String,
    used_ms: u64,
}

/// One device's transaction state: what it offers, and the one open record per scope.
#[derive(Default)]
struct DeviceTxns {
    /// What this device said about the transaction tools; `None` is "not asked yet".
    support: Option<TxnSupport>,
    /// The one working device-scope transaction for this machine.
    device: Option<OpenTxn>,
    /// The one working session-bound transaction per session on this machine.
    session: HashMap<String, OpenTxn>,
}

/// The console's transaction book: one entry per device, each with its **own** lock.
///
/// **THE OUTER MAP IS NEVER HELD ACROSS AN `await`.** It is a `std::sync::Mutex` touched only to
/// find or insert a device's entry, and every entry is its own `tokio::sync::Mutex`. A begin or a
/// commit waits on the device through that device's lock alone, so a connected but unresponsive
/// machine cannot stall another machine's forwarding (review, 2026-11-17).
#[derive(Default)]
pub(super) struct TxnBook {
    devices: Mutex<HashMap<String, Arc<tokio::sync::Mutex<DeviceTxns>>>>,
}

impl TxnBook {
    /// This device's entry, created on first use. The outer lock is released before it returns.
    fn entry(&self, device_id: &str) -> Arc<tokio::sync::Mutex<DeviceTxns>> {
        let mut devices = lock(&self.devices);
        devices.entry(device_id.to_owned()).or_default().clone()
    }
}

/// Why a console-owned transaction could not be attached to a call.
pub(super) enum TxnUnavailable {
    /// The channel could not carry the frame: the same link failure any call maps.
    Link(RequestError),
    /// The device took the frame and did not answer inside the console's bound.
    Timeout,
    /// The device answered the begin with its own refusal, already rendered for the caller.
    Refused(Box<Response>),
}

/// The one transaction a forwarded call rides, and the exchange that carried it.
pub(super) struct TaggedExchange {
    pub(super) answered: Answered,
    pub(super) trace: String,
    pub(super) txn: Option<String>,
    /// The implicit session-bound transaction this call opened for itself, when it did.
    pub(super) one_shot: Option<OneShot>,
}

/// A tagged exchange that did not happen, with the transaction and trace the record names for it.
pub(super) struct TaggedFailure {
    pub(super) error: TxnUnavailable,
    pub(super) trace: String,
    pub(super) txn: Option<String>,
}

/// The name a device is called in the console's own purpose: the operator's name when it has one,
/// otherwise the short id the rest of the console prints.
pub(super) fn device_txn_label(app: &AppState, device_id: &str) -> String {
    lock(&app.devices)
        .get(device_id)
        .and_then(|device| device.name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| short_device_id(device_id))
}

/// The purpose of the device-scope transaction: the console's declaration, not the caller's.
fn device_txn_purpose(app: &AppState, device_id: &str) -> String {
    format!("your console on {}", device_txn_label(app, device_id))
}

/// The purpose of a session-bound transaction: a person typing is named as typing; any other
/// session call is the person watching the same session. Never a client's claim.
fn session_txn_purpose(tool: &str, session: &str) -> String {
    if tool == "terminal.write" {
        format!("your typing on {session}")
    } else {
        format!("your console on {session}")
    }
}

/// The arguments object of a request, created when the call has none, or `None` when the request's
/// shape cannot carry one (a malformed call the device refuses on its own).
pub(super) fn request_arguments_mut(
    request: &mut Value,
) -> Option<&mut serde_json::Map<String, Value>> {
    let params = request.get_mut("params")?.as_object_mut()?;
    let arguments = params
        .entry("arguments")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    arguments.as_object_mut()
}

/// Whether a begin's refusal is a build that does not offer the transaction tools.
///
/// A device older than the tools answers the `txn.begin` call as a name it does not know. **The
/// current gate treats an unknown name as `Required`**, so a build that has the gate but not the
/// tools answers `txn_required` instead; both mean the same thing here and neither is a refusal the
/// operator has to read.
fn names_no_transaction_tool(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("unknown tool")
        || lower.contains("no such tool")
        || message.contains("txn_required")
}

/// The sentence inside a refused begin, bounded like every other detail the console keeps.
pub(super) fn begin_refusal(reply: &Reply) -> Option<String> {
    match reply {
        Reply::Error(error) => error
            .get("error")
            .and_then(|body| body.get("message"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        Reply::Result(_) => {
            let result = tool_result(reply)?;
            if result.get("isError").and_then(Value::as_bool) == Some(true) {
                tool_text(reply).map(str::to_owned)
            } else {
                None
            }
        }
    }
}

/// The open record an `txn_already_open` refusal names, when the device sent one.
///
/// **A CONSOLE'S HOLDER SURVIVES ITS OWN RESTART.** The device keeps the working record of
/// `console·operator`, and the id is otherwise unrecoverable, so the refusal carries it (with the
/// purpose it declared) in `structuredContent`. A refusal from a device too old to name the record
/// has no data and is surfaced as a sentence.
fn already_open_record(reply: &Reply) -> Option<(String, String)> {
    let result = tool_result(reply)?;
    if result.get("isError").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let data = result.get("structuredContent")?;
    Some((
        data.get("txn")?.as_str()?.to_owned(),
        data.get("purpose")?.as_str()?.to_owned(),
    ))
}

/// What a `txn.begin` answer was: a minted id, a device without the tools, the record already
/// holding the slot, or a refusal.
pub(super) enum BeginAnswer {
    Id(String),
    NoTool,
    /// The device holds an open record for this holder; its own sentence is already rendered for
    /// the case where the console cannot use it.
    AlreadyOpen {
        txn: String,
        purpose: String,
        refusal: Box<Response>,
    },
    Refused(Box<Response>),
}

/// Parse one `txn.begin` answer into the id it minted, the fact that the device does not offer the
/// tools, the record holding the slot, or the device's own refusal sentence.
pub(super) fn begin_answer(reply: &Reply) -> BeginAnswer {
    if let Some(sentence) = begin_refusal(reply) {
        if names_no_transaction_tool(&sentence) {
            return BeginAnswer::NoTool;
        }
        let refusal = Box::new(
            ApiError::bad_gateway("transaction_unavailable")
                .saying(sentence)
                .into_response(),
        );
        if let Some((txn, purpose)) = already_open_record(reply) {
            return BeginAnswer::AlreadyOpen {
                txn,
                purpose,
                refusal,
            };
        }
        return BeginAnswer::Refused(refusal);
    }
    let id = tool_text(reply)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|answer| answer.get("txn").and_then(Value::as_str).map(str::to_owned));
    match id {
        Some(id) if !id.is_empty() => BeginAnswer::Id(id),
        _ => BeginAnswer::Refused(Box::new(
            ApiError::bad_gateway("transaction_unavailable")
                .saying("the device answered txn.begin without a transaction id")
                .into_response(),
        )),
    }
}

/// One console-origin call over the device's channel, under the operator's own scope.
///
/// Not [`proxy_reply`]: the console's bookkeeping is not the operator's action, so it writes no
/// audit line and no live row. The device's journal still records the call, and the minted trace is
/// what the console's relay uses to drop the device's copy rather than drawing it twice.
async fn console_exchange(
    app: &AppState,
    device_id: &str,
    tool: &str,
    arguments: Value,
) -> Result<Reply, TxnUnavailable> {
    let scope = operator_scope(device_id);
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let trace = app.channels.mint_trace();
    let answer = tokio::time::timeout(
        app.mcp_timeout,
        app.channels
            .request(device_id, request, &RequestAuth::Token(&scope), &trace),
    )
    .await;
    match answer {
        Err(_) => Err(TxnUnavailable::Timeout),
        Ok(Err(error)) => Err(TxnUnavailable::Link(error)),
        Ok(Ok(reply)) => Ok(reply),
    }
}

/// Open a transaction on the device and answer its id, or say the device has no transaction tools.
///
/// **A RESTARTED CONSOLE RECOVERS ITS OWN SLOT, ONCE.** The console's holder is the same before and
/// after its process restarts, so the device may answer `txn_already_open` with the record it kept.
/// If that record declares this same purpose it is adopted — the calls continue the record the
/// console itself opened earlier. A record with another purpose is ended once and one fresh begin
/// is made; the second answer is either an id or the device's sentence, never another attempt.
async fn begin_console_txn(
    app: &AppState,
    device_id: &str,
    session: Option<&str>,
    purpose: &str,
) -> Result<Option<String>, TxnUnavailable> {
    let arguments = match session {
        Some(session) => json!({ "session": session, "purpose": purpose }),
        None => json!({ "purpose": purpose }),
    };
    let reply = console_exchange(app, device_id, "txn.begin", arguments.clone()).await?;
    match begin_answer(&reply) {
        BeginAnswer::Id(id) => Ok(Some(id)),
        BeginAnswer::NoTool => Ok(None),
        BeginAnswer::AlreadyOpen {
            txn, purpose: open, ..
        } if open == purpose => Ok(Some(txn)),
        BeginAnswer::AlreadyOpen { txn, .. } => {
            // The open record is this holder's own, so the console may end it as its author. One
            // abort, then one begin: a console that could loop here would end records it cannot
            // explain, and the device's second answer is the one the caller reads.
            abort_console_txn(app, device_id, &txn).await;
            let reply = console_exchange(app, device_id, "txn.begin", arguments).await?;
            match begin_answer(&reply) {
                BeginAnswer::Id(id) => Ok(Some(id)),
                BeginAnswer::NoTool => Ok(None),
                BeginAnswer::AlreadyOpen { refusal, .. } | BeginAnswer::Refused(refusal) => {
                    Err(TxnUnavailable::Refused(refusal))
                }
            }
        }
        BeginAnswer::Refused(response) => Err(TxnUnavailable::Refused(response)),
    }
}

/// End one console-owned transaction this console no longer knows, before it begins a new one.
///
/// Best effort: a device that refuses the abort leaves the record working, and the following begin
/// surfaces the device's own sentence. The reason is the console's declaration, not a guess.
async fn abort_console_txn(app: &AppState, device_id: &str, txn: &str) {
    let _ = console_exchange(
        app,
        device_id,
        "txn.abort",
        json!({
            "txn": txn,
            "reason": "the console no longer has this record; it ends it and begins a new one",
        }),
    )
    .await;
}

/// End one console-owned transaction. Best effort: a device that does not answer leaves the record
/// open, which is the honest state a reader sees; the console never pretends it ended.
async fn commit_console_txn(app: &AppState, device_id: &str, txn: &str) {
    let _ = console_exchange(app, device_id, "txn.commit", json!({ "txn": txn })).await;
}

/// Forget a cached id the device no longer holds, so the next call begins a fresh one.
pub(super) async fn forget_console_txn(app: &AppState, device_id: &str, txn: &str) {
    let entry = app.txns.entry(device_id);
    let mut book = entry.lock().await;
    if book.device.as_ref().is_some_and(|open| open.id == txn) {
        book.device = None;
    }
    let stale: Vec<String> = book
        .session
        .iter()
        .filter(|(_, open)| open.id == txn)
        .map(|(key, _)| key.clone())
        .collect();
    for key in stale {
        book.session.remove(&key);
    }
}

/// Whether a successful `terminal.close` answer carries the new cleanup fact.
///
/// The field's presence is the compatibility signal: `txn_aborted: null` still means the device
/// owns session cleanup, so the console forgets its cache without sending a redundant commit. An
/// older device omits the field and keeps the legacy post-close commit path.
pub(super) fn terminal_close_reports_txn_cleanup(reply: &Reply) -> bool {
    tool_text(reply)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .is_some_and(|body| body.get("txn_aborted").is_some())
}

/// End the session-bound transaction a closed session left open.
pub(super) async fn close_session_txn(app: &AppState, device_id: &str, session: &str) {
    let entry = app.txns.entry(device_id);
    let open = entry.lock().await.session.remove(session);
    if let Some(open) = open {
        commit_console_txn(app, device_id, &open.id).await;
    }
}

/// Forget the session-bound transaction a new device already ended during `terminal.close`.
pub(super) async fn forget_session_txn(app: &AppState, device_id: &str, session: &str) {
    app.txns
        .entry(device_id)
        .lock()
        .await
        .session
        .remove(session);
}

/// The one working device-scope transaction for this machine, begun lazily.
///
/// Only this device's entry is locked while the begin/commit is in flight; another device's
/// forwarding takes its own entry and never waits here.
pub(super) async fn device_txn(
    app: &AppState,
    device_id: &str,
) -> Result<Option<String>, TxnUnavailable> {
    let now = (app.now)();
    let entry = app.txns.entry(device_id);
    let mut book = entry.lock().await;
    if book.support == Some(TxnSupport::Absent) {
        return Ok(None);
    }
    if let Some(open) = book.device.as_mut() {
        if now.saturating_sub(open.used_ms) < CONSOLE_TXN_IDLE_MS {
            open.used_ms = now;
            return Ok(Some(open.id.clone()));
        }
    }
    // The record was idle: end it before opening the next one, so a reader never sees two working
    // records for one machine. A commit that fails leaves the old record open; the begin below then
    // says what the device thinks of that slot.
    if let Some(stale) = book.device.take() {
        commit_console_txn(app, device_id, &stale.id).await;
    }
    let purpose = device_txn_purpose(app, device_id);
    match begin_console_txn(app, device_id, None, &purpose).await? {
        Some(id) => {
            book.device = Some(OpenTxn {
                id: id.clone(),
                used_ms: now,
            });
            book.support = Some(TxnSupport::Present);
            Ok(Some(id))
        }
        None => {
            book.support = Some(TxnSupport::Absent);
            Ok(None)
        }
    }
}

/// The one working session-bound transaction for this session, begun lazily.
pub(super) async fn session_txn(
    app: &AppState,
    device_id: &str,
    session: &str,
    tool: &str,
) -> Result<Option<String>, TxnUnavailable> {
    let now = (app.now)();
    let entry = app.txns.entry(device_id);
    let mut book = entry.lock().await;
    if book.support == Some(TxnSupport::Absent) {
        return Ok(None);
    }
    if let Some(open) = book.session.get_mut(session) {
        if now.saturating_sub(open.used_ms) < CONSOLE_TXN_IDLE_MS {
            open.used_ms = now;
            return Ok(Some(open.id.clone()));
        }
    }
    if let Some(stale) = book.session.remove(session) {
        commit_console_txn(app, device_id, &stale.id).await;
    }
    let purpose = session_txn_purpose(tool, session);
    match begin_console_txn(app, device_id, Some(session), &purpose).await? {
        Some(id) => {
            book.session.insert(
                session.to_owned(),
                OpenTxn {
                    id: id.clone(),
                    used_ms: now,
                },
            );
            book.support = Some(TxnSupport::Present);
            Ok(Some(id))
        }
        None => {
            book.support = Some(TxnSupport::Absent);
            Ok(None)
        }
    }
}
