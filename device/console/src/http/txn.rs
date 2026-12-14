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
use std::time::Duration;

use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::channels::{Answered, Reply, RequestAuth, RequestError};
use summrise_core::{session_arg, txn_policy, TxnPolicy, WORKING_TXN_ARG};

use super::begin::{begin_answer, begin_refusal, BeginAnswer};
use super::reply::{tool_failure, tool_result, tool_text};
use super::wait::WAIT_BACKSTOP_GRACE;
use super::{
    lock, operator_scope, requested_arguments, requested_tool, short_device_id, ApiError, AppState,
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
fn terminal_close_reports_txn_cleanup(reply: &Reply) -> bool {
    tool_text(reply)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .is_some_and(|body| body.get("txn_aborted").is_some())
}

/// End the session-bound transaction a closed session left open.
async fn close_session_txn(app: &AppState, device_id: &str, session: &str) {
    let entry = app.txns.entry(device_id);
    let open = entry.lock().await.session.remove(session);
    if let Some(open) = open {
        commit_console_txn(app, device_id, &open.id).await;
    }
}

/// Forget the session-bound transaction a new device already ended during `terminal.close`.
async fn forget_session_txn(app: &AppState, device_id: &str, session: &str) {
    app.txns
        .entry(device_id)
        .lock()
        .await
        .session
        .remove(session);
}

/// End the transaction a successfully closed terminal session left behind.
///
/// The proxy calls this once it knows the `terminal.close` answer was a success: new devices
/// abort the session-bound record themselves and say so in the first text JSON, so the console
/// only forgets its cached id; an older device omits that fact and keeps the legacy post-close
/// commit.
pub(super) async fn finish_closed_session(
    app: &AppState,
    device_id: &str,
    session: &str,
    reply: &Reply,
) {
    if terminal_close_reports_txn_cleanup(reply) {
        forget_session_txn(app, device_id, session).await;
    } else {
        close_session_txn(app, device_id, session).await;
    }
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

/// The implicit session-bound transaction a client's bare `runs.exec` rides (MCP P2).
///
/// A client credential may not begin a device-scope transaction and a session-less machine call
/// without one is refused `session_required`, so the console opens both on the caller's behalf:
/// one terminal session, one transaction bound to it, the call tagged with the transaction, and the
/// transaction ended when the call returns. The ids are handed back in the result.
pub(super) struct OneShot {
    pub(super) session: String,
    pub(super) txn: String,
}

/// Whether an argument is absent: missing, or JSON null. An empty `txn` string is absent too, the
/// same rule [`tag_request`] applies.
fn absent_argument(arguments: &Value, key: &str) -> bool {
    match arguments.get(key) {
        None | Some(Value::Null) => true,
        Some(value) if key == WORKING_TXN_ARG => value.as_str() == Some(""),
        Some(_) => false,
    }
}

/// Whether this request is a bare `runs.exec`: the tool, with neither a session nor a transaction
/// the caller named. Any explicit value keeps the caller's behavior exactly.
pub(super) fn bare_runs_exec(request: &Value) -> bool {
    if requested_tool(request).ok().flatten() != Some("runs.exec") {
        return false;
    }
    let arguments = requested_arguments(request);
    absent_argument(arguments, "session") && absent_argument(arguments, WORKING_TXN_ARG)
}

/// The session id a `terminal.create` answer minted: its text JSON body, else its structured one.
fn created_session(reply: &Reply) -> Option<String> {
    let body: Value = serde_json::from_str(tool_text(reply)?).ok()?;
    if let Some(id) = body.get("id").and_then(Value::as_str) {
        return Some(id.to_owned());
    }
    tool_result(reply)?
        .get("structuredContent")?
        .get("id")?
        .as_str()
        .map(str::to_owned)
}

/// One console-orchestrated call on the caller's behalf, under the caller's own credential.
///
/// Not [`console_exchange`]: the implicit session and transaction are the caller's work, so they
/// ride the caller's grant, and a grant that does not reach them is refused by the device exactly
/// as the caller's own call would be.
async fn granted_exchange(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    tool: &str,
    arguments: Value,
) -> Result<Reply, TxnUnavailable> {
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let trace = app.channels.mint_trace();
    let answer = tokio::time::timeout(
        app.mcp_timeout,
        app.channels.request(device_id, request, auth, &trace),
    )
    .await;
    match answer {
        Err(_) => Err(TxnUnavailable::Timeout),
        Ok(Err(error)) => Err(TxnUnavailable::Link(error)),
        Ok(Ok(reply)) => Ok(reply),
    }
}

/// Close the implicit session a one-shot call opened. Best effort: a device that does not answer
/// leaves it open, which is the honest state a reader sees.
async fn close_one_shot_session(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    session: &str,
) {
    let _ = granted_exchange(
        app,
        device_id,
        auth,
        "terminal.close",
        json!({ "id": session }),
    )
    .await;
}

/// End the implicit transaction: commit the work, or abort it and close its session when the call
/// did not succeed. Never both, and exactly once.
async fn end_one_shot(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    one: &OneShot,
    failed: bool,
) {
    if failed {
        let _ = granted_exchange(
            app,
            device_id,
            auth,
            "txn.abort",
            json!({
                "txn": one.txn,
                "reason": "the one-shot call did not succeed; the console ends its own record",
            }),
        )
        .await;
        close_one_shot_session(app, device_id, auth, &one.session).await;
    } else {
        let _ = granted_exchange(
            app,
            device_id,
            auth,
            "txn.commit",
            json!({ "txn": one.txn }),
        )
        .await;
    }
}

/// Open the implicit session and transaction for a bare `runs.exec`, when the caller's grant can
/// reach `terminal.create`; tag the request with the transaction it minted.
///
/// A grant that cannot create a session gets today's behavior unchanged: the call is forwarded
/// untagged and the device's own gate answers it. A device without the transaction tools is the
/// same: the one session is closed and the call goes untagged, as an old device expects.
async fn begin_one_shot(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    request: &mut Value,
) -> Result<Option<OneShot>, TxnUnavailable> {
    if !bare_runs_exec(request) || !summrise_core::auth::permits(auth.tools(), "terminal.create") {
        return Ok(None);
    }
    let created = granted_exchange(
        app,
        device_id,
        auth,
        "terminal.create",
        json!({ "kind": "pty" }),
    )
    .await?;
    let session = match created_session(&created) {
        Some(session) => session,
        None => {
            let sentence = begin_refusal(&created).unwrap_or_else(|| {
                "the device answered terminal.create without a session id".to_owned()
            });
            return Err(TxnUnavailable::Refused(Box::new(
                ApiError::bad_gateway("session_unavailable")
                    .saying(sentence)
                    .into_response(),
            )));
        }
    };
    let purpose = format!("one runs.exec on {}", device_txn_label(app, device_id));
    let begun = match granted_exchange(
        app,
        device_id,
        auth,
        "txn.begin",
        json!({ "session": session, "purpose": purpose }),
    )
    .await
    {
        Ok(begun) => begun,
        Err(error) => {
            close_one_shot_session(app, device_id, auth, &session).await;
            return Err(error);
        }
    };
    match begin_answer(&begun) {
        BeginAnswer::Id(txn) => {
            if let Some(arguments) = request_arguments_mut(request) {
                arguments.insert(WORKING_TXN_ARG.to_owned(), json!(txn));
            }
            Ok(Some(OneShot { session, txn }))
        }
        BeginAnswer::NoTool => {
            close_one_shot_session(app, device_id, auth, &session).await;
            Ok(None)
        }
        // A record already holds the caller's slot. It is not the console's to end: the device's
        // own refusal is the answer, and the session this call opened is closed again.
        BeginAnswer::AlreadyOpen { refusal, .. } | BeginAnswer::Refused(refusal) => {
            close_one_shot_session(app, device_id, auth, &session).await;
            Err(TxnUnavailable::Refused(refusal))
        }
    }
}

/// Copy the implicit session and transaction ids into the call's own result, beside the run's
/// facts, so the caller can group or continue the work it did not open itself.
pub(super) fn attach_one_shot_ids(reply: &mut Reply, one: &OneShot) {
    let Reply::Result(response) = reply else {
        return;
    };
    let result = match response.get_mut("result") {
        Some(result) => result,
        None => response,
    };
    if let Some(structured) = result
        .get_mut("structuredContent")
        .and_then(Value::as_object_mut)
    {
        structured.insert("txn".to_owned(), json!(one.txn));
        structured.insert("session".to_owned(), json!(one.session));
        structured.insert("auto".to_owned(), json!(true));
    }
    let Some(text) = result
        .get_mut("content")
        .and_then(|content| content.get_mut(0))
        .and_then(|item| item.get_mut("text"))
    else {
        return;
    };
    let Some(mut body) = text
        .as_str()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
    else {
        return;
    };
    let Some(object) = body.as_object_mut() else {
        return;
    };
    object.insert("txn".to_owned(), json!(one.txn));
    object.insert("session".to_owned(), json!(one.session));
    object.insert("auto".to_owned(), json!(true));
    *text = json!(body.to_string());
}

/// **THE ONE PLACE A CONSOLE-FORWARDED FRAME IS TAGGED.**
///
/// The policy is read from `summrise_core::registry` — the same table the device's gate reads — so
/// the exempt and bootstrap sets are never copied into the console. A transaction is attached only
/// when the call is `Required`, the console made it on a human's behalf (`auto`), and the device
/// still has the tools. An explicit `txn` the caller wrote is the caller's own declaration and is
/// left alone. A client token's call never reaches here with `auto`.
pub(super) async fn tag_request(
    app: &AppState,
    device_id: &str,
    request: &mut Value,
    auto: bool,
) -> Result<Option<String>, TxnUnavailable> {
    if !auto {
        return Ok(None);
    }
    let Some(tool) = requested_tool(request).ok().flatten().map(str::to_owned) else {
        return Ok(None);
    };
    // A name this console does not know is the device's to refuse; the device's own default is
    // `Required`, so an unknown tool (a plugin's) is tagged rather than let through untagged.
    let policy = txn_policy(&tool).unwrap_or(TxnPolicy::Required);
    if policy != TxnPolicy::Required {
        return Ok(None);
    }
    let Some(arguments) = request_arguments_mut(request) else {
        return Ok(None);
    };
    if arguments
        .get(WORKING_TXN_ARG)
        .and_then(Value::as_str)
        .is_some_and(|txn| !txn.is_empty())
    {
        return Ok(None);
    }
    let session = session_arg(&tool)
        .and_then(|argument| arguments.get(argument))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let txn = match &session {
        Some(session) => session_txn(app, device_id, session, &tool).await?,
        None => device_txn(app, device_id).await?,
    };
    if let Some(txn) = &txn {
        arguments.insert(WORKING_TXN_ARG.to_owned(), json!(txn));
    }
    Ok(txn)
}

/// Whether an answer says the transaction a call rode is no longer open on the device.
///
/// Only `txn_unknown` and `txn_ended` are retried: the device restarted or the record was ended
/// elsewhere, and the call never ran. A scope or session mismatch is a bug in the console's own
/// resolution and must be read, not papered over.
pub(super) fn transaction_gone(reply: &Reply) -> bool {
    let Some(sentence) = begin_refusal(reply) else {
        return false;
    };
    sentence.contains("txn_unknown") || sentence.contains("txn_ended")
}

/// Give a refusal a machine-readable next step beside its sentence.
///
/// The refusal names a fix the client cannot read off the code alone: the transaction the call
/// rode has ended (`txn_ended`), or the call must ride a session (`session_required`). The prose
/// already says what to do; this adds the same fact as data a client can act on without parsing
/// English: `error.data.next` on a JSON-RPC error, `result.structuredContent.next` on a tool-level
/// `isError` answer. The object is [`crate::mcp::next_step`]'s bounded shape. Any other answer is
/// left byte-identical, and an existing `next`/`structuredContent` field is never overwritten.
///
/// For `session_required` the step also carries the exact first call — `next.call` with the tool,
/// the device that refused, and the arguments — so an agent does not have to guess the device or
/// turn prose into a call. The hint remains a declaration of what the caller must do: the caller
/// still makes that call under its own credential and the device still gates it. Nothing here
/// creates a session, opens a transaction, or admits a call the device would refuse.
pub(super) fn add_refusal_next_hint(reply: &mut Reply, device_id: &str) {
    let Some(sentence) = begin_refusal(reply) else {
        return;
    };
    let mut next = if sentence.contains("txn_ended") {
        let mut next = crate::mcp::next_step(
            "begin_txn",
            "the transaction this call rode has ended; begin a new one with txn.begin, then retry the call",
        );
        next["tool"] = json!("txn.begin");
        next["reason"] = json!("txn_ended");
        next
    } else if sentence.contains("session_required") {
        let mut next = crate::mcp::next_step(
            "create_session",
            &format!(
                "call terminal.create {{device: {device_id}, kind: pty}}; \
                 then txn.begin {{session, purpose}}; pass txn on this call"
            ),
        );
        next["tool"] = json!("terminal.create");
        next["reason"] = json!("session_required");
        next["call"] = json!({
            "tool": "terminal.create",
            "device": device_id,
            "arguments": { "kind": "pty" },
        });
        next
    } else {
        return;
    };
    match reply {
        Reply::Error(error) => {
            let Some(inner) = error.get_mut("error") else {
                return;
            };
            match inner.get_mut("data") {
                Some(Value::Object(data)) => {
                    data.entry("next").or_insert(next.take());
                }
                Some(data) => *data = json!({ "next": next }),
                None => inner["data"] = json!({ "next": next }),
            }
        }
        Reply::Result(result) => {
            let Some(object) = result.as_object_mut() else {
                return;
            };
            if object.get("isError").and_then(Value::as_bool) != Some(true) {
                return;
            }
            match object.get_mut("structuredContent") {
                Some(Value::Object(structured)) => {
                    structured.entry("next").or_insert(next.take());
                }
                Some(structured) => *structured = json!({ "next": next }),
                None => {
                    object.insert("structuredContent".to_owned(), json!({ "next": next }));
                }
            }
        }
    }
}

/// Send one exchange and keep the machine's position for it.
async fn send_once(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    request: &Value,
    trace: &str,
    wait: Option<Duration>,
) -> Result<Answered, TxnUnavailable> {
    let answer = match wait {
        Some(wait) => {
            tokio::time::timeout(
                wait + WAIT_BACKSTOP_GRACE,
                app.channels.request_within_acknowledged(
                    device_id,
                    request.clone(),
                    auth,
                    trace,
                    wait,
                ),
            )
            .await
        }
        None => {
            tokio::time::timeout(
                app.mcp_timeout,
                app.channels
                    .request_acknowledged(device_id, request.clone(), auth, trace),
            )
            .await
        }
    };
    match answer {
        Err(_) => Err(TxnUnavailable::Timeout),
        Ok(Err(error)) => Err(TxnUnavailable::Link(error)),
        Ok(Ok(answered)) => Ok(answered),
    }
}

/// Tag one exchange and send it, re-beginning **once** when the device says the cached transaction
/// is gone. More than one re-begin would be a loop against a device whose answer the console has
/// already read; the second refusal is the caller's to see.
pub(super) async fn exchange_tagged(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    mut request: Value,
    wait: Option<Duration>,
    auto: bool,
) -> Result<TaggedExchange, TaggedFailure> {
    let mut trace = app.channels.mint_trace();
    // **MCP P2: A CLIENT'S BARE `runs.exec` RIDES AN IMPLICIT SESSION-BOUND TRANSACTION.** The
    // console opens a session and its transaction under the caller's grant, tags the call, and
    // ends the transaction when the call returns. Any explicit session or txn keeps the old path.
    let one_shot = if auto {
        None
    } else {
        match begin_one_shot(app, device_id, auth, &mut request).await {
            Ok(one_shot) => one_shot,
            Err(error) => {
                return Err(TaggedFailure {
                    error,
                    trace,
                    txn: None,
                })
            }
        }
    };
    let mut txn = match tag_request(app, device_id, &mut request, auto).await {
        Ok(txn) => txn.or_else(|| one_shot.as_ref().map(|one| one.txn.clone())),
        Err(error) => {
            if let Some(one) = &one_shot {
                end_one_shot(app, device_id, auth, one, true).await;
            }
            return Err(TaggedFailure {
                error,
                trace,
                txn: None,
            });
        }
    };
    let mut answer = send_once(app, device_id, auth, &request, &trace, wait).await;
    // A one-shot record is used once: a re-begin would be a second transaction for the same call.
    if one_shot.is_none() {
        if let Ok(answered) = &answer {
            if let Some(stale) = txn.as_deref().filter(|_| transaction_gone(&answered.reply)) {
                forget_console_txn(app, device_id, stale).await;
                if let Some(arguments) = request_arguments_mut(&mut request) {
                    arguments.remove(WORKING_TXN_ARG);
                }
                trace = app.channels.mint_trace();
                txn = match tag_request(app, device_id, &mut request, auto).await {
                    Ok(txn) => txn,
                    Err(error) => return Err(TaggedFailure { error, trace, txn }),
                };
                answer = send_once(app, device_id, auth, &request, &trace, wait).await;
            }
        }
    }
    match answer {
        Ok(answered) => {
            if let Some(one) = &one_shot {
                let failed = tool_failure(&answered.reply, Some("runs.exec")).is_some();
                end_one_shot(app, device_id, auth, one, failed).await;
            }
            Ok(TaggedExchange {
                answered,
                trace,
                txn,
                one_shot,
            })
        }
        Err(error) => {
            if let Some(one) = &one_shot {
                end_one_shot(app, device_id, auth, one, true).await;
            }
            Err(TaggedFailure { error, trace, txn })
        }
    }
}

/// Copy the fields only a transaction's own answer knows into the row the page draws: the id a
/// `txn.begin` minted, and the receipt a `commit`/`abort` answered. Returns the id the row joins.
pub(super) fn copy_transaction_answer(
    tool: Option<&str>,
    reply: &Reply,
    evidence: &mut Option<Value>,
) -> Option<String> {
    let tool = tool?;
    if !tool.starts_with("txn.") {
        return None;
    }
    let answer: Value = serde_json::from_str(tool_text(reply)?).ok()?;
    let txn = answer
        .get("txn")
        .and_then(Value::as_str)
        .map(str::to_owned)?;
    let evidence = evidence.get_or_insert_with(|| json!({}));
    if let Some(object) = evidence.as_object_mut() {
        object.insert("txn".to_owned(), json!(txn));
        if matches!(tool, "txn.commit" | "txn.abort") {
            object.insert("receipt".to_owned(), answer);
        }
    }
    Some(txn)
}
