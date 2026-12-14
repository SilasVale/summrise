//! The audit/journal join: `/audit/join` asks a machine's journal which of the traces the page
//! drew it still holds.
//!
//! Split from `http/audit.rs` (its third cut): the route, its query and answer shapes, the
//! readers of the device's answer, and the exchange failure mapping. `http/audit.rs` re-exports
//! the handler, so the router keeps reading `audit::audit_join`; the exchange it asks through
//! lives in `audit/exchange.rs`.

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::channels::{Reply, RequestError};
use crate::http::reply::{error_code, error_message, tool_result, tool_text};
use crate::http::tools::LiveToolsError;
use crate::http::{
    audit_device_id, owned_address, unknown_device, ApiError, AppState, OperatorSession,
    TxnUnavailable,
};
use crate::workspace::WS_AUDIT_DENIED;

use super::exchange::journal_exchange;

/// The most traces one join may ask about.
///
/// The page marks one Activity window and asks about the traces it drew, at most this many. The
/// device accepts a larger list than this, but nothing the console draws ever needs one: the bound
/// keeps a single read from asking a machine to scan for an unbounded set of names, and the refusal
/// is the console's own sentence rather than a device's.
const MAX_JOIN_TRACES: usize = 128;

/// The longest one trace may be. The console mints every trace on a proxied call, so a caller
/// asking about a longer string is not asking about a call this console recorded.
const MAX_JOIN_TRACE_CHARS: usize = 128;

/// The `?device=&traces=` shape `/audit/join` reads.
///
/// `traces` arrives as one comma-separated string because it is a GET whose answer is a read, and
/// repeated parameters would need a decoder this route does not have. The order is the caller's
/// and is kept: the device answers in it, and a page that renders the mark keeps its own order
/// too — the arrays are its own traces back, not a set.
#[derive(Deserialize)]
pub(crate) struct JoinQuery {
    device: Option<String>,
    traces: Option<String>,
}

/// `GET /audit/join?device=&traces=`: which of these calls the machine's journal still holds.
///
/// One proxied call is two records that share `trace.call`: the console's audit line and the
/// machine's `call.started`/`call.finished|denied` pair. Only the machine can say which pairs its
/// journal still retains — an interval would be a guess, because a rotated journal is not
/// contiguous with a rotated audit file. So this route asks the device's own `journal.get` over
/// the channel, once per window, and relays the answer unchanged.
///
/// **IT WRITES NO AUDIT LINE AND NO LIVE EVENT.** A join is not an operator action; it is the page
/// asking a question about the window it is already drawing. A read that audited itself would grow
/// the very window it describes, and one Activity row per window would be the console narrating
/// its own reading. The frame still carries a trace the console minted, so the console's relay
/// drops the `call.*` pair the machine writes for the read — the machine's journal records that it
/// was read, and Activity does not grow a row for it.
pub(crate) async fn audit_join(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<JoinQuery>,
) -> Response {
    let Some(presented) = query.device else {
        return ApiError::bad_request("device_required")
            .saying("name the machine whose journal to read; ?device= takes its id")
            .into_response();
    };
    let Some(device_id) = audit_device_id(&presented) else {
        return unknown_device(&presented).into_response();
    };
    // A journal cursor is address-shaped: an id this workspace does not hold - another
    // workspace's row or none at all - gets the same 404 and no rows; the registry is keyed by
    // (owner, id), so there is nothing here to tell the two apart.
    if let Err(error) = owned_address(&app, &device_id, WS_AUDIT_DENIED) {
        return error.into_response();
    }
    let traces = match join_traces(query.traces.as_deref().unwrap_or_default()) {
        Ok(traces) => traces,
        Err(error) => return error.into_response(),
    };
    let asked = traces.len();
    let outcome = read_journal_join(&app, &device_id, &traces).await;
    let mut view = JoinView {
        device: device_id.clone(),
        asked,
        joined: Vec::new(),
        missing: Vec::new(),
        unknown: false,
        journal: false,
        bounded: false,
        oldest_seq: 0,
        last_seq: 0,
        // The moment the answer was built, on the console's clock: it dates the read, not the
        // machine's journal, whose two ends are the seq bounds below.
        read_at_ms: (app.now)(),
        reason: None,
    };
    match outcome {
        Ok(facts) => {
            view.joined = facts.joined;
            view.missing = facts.missing;
            view.journal = facts.journal;
            view.bounded = facts.bounded;
            view.oldest_seq = facts.oldest_seq;
            view.last_seq = facts.last_seq;
        }
        Err(JoinUnreadable::Transport(error)) => {
            return error.refusal(&app, &device_id).into_response();
        }
        Err(JoinUnreadable::Refused(response)) => return *response,
        // A device that answered but could not answer THIS question leaves every row unanswered.
        // The page draws no claim about a machine it could not ask, and `reason` is for the operator
        // and the tests: the page ignores it and reads `unknown` alone.
        Err(JoinUnreadable::Unanswered(reason)) => {
            view.unknown = true;
            view.reason = Some(reason);
        }
    }
    Json(view).into_response()
}

/// One join as `/audit/join` serves it: the fixed wire contract the page reads.
///
/// `device` is the canonical id, not the one the caller presented, so the page's own key matches
/// the audit lines' `device_id`. `read_at_ms` is the console's clock when the answer was built;
/// it dates the read, not the machine's journal, whose bounds are `oldest_seq`/`last_seq`.
#[derive(serde::Serialize)]
struct JoinView {
    device: String,
    asked: usize,
    joined: Vec<String>,
    missing: Vec<String>,
    unknown: bool,
    journal: bool,
    bounded: bool,
    oldest_seq: u64,
    last_seq: u64,
    read_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

/// The device's own facts about a join, already relayed unchanged.
struct JoinFacts {
    joined: Vec<String>,
    missing: Vec<String>,
    journal: bool,
    bounded: bool,
    oldest_seq: u64,
    last_seq: u64,
}

/// Why a join has no facts: the device could not be reached, or answered something else.
enum JoinUnreadable {
    /// The machine could not be asked. This is a link failure, not an answer: it is refused with the
    /// same 503/504 sentence every other per-device read uses, so one silence reads one way.
    Transport(LiveToolsError),
    /// The console could not obtain the transaction the read needs; the device's own refusal is
    /// already rendered and crosses unchanged.
    Refused(Box<Response>),
    /// The device answered, and its answer is not a join: an older build that does not offer the
    /// tool, or a result this console cannot read. The route answers 200 with `unknown`.
    Unanswered(&'static str),
}

/// Parse the comma-separated trace list, or the 400 that names the rule it broke.
///
/// The order is the caller's and duplicates are kept: the device answers in that order, and the page
/// deduplicates its own side because it is the page's window that repeats a trace. Every rule here
/// is a bound the device also enforces; the console states it first so the operator reads one
/// sentence about one request, not a device refusal relayed through two layers.
fn join_traces(text: &str) -> Result<Vec<String>, ApiError> {
    let traces: Vec<&str> = text.split(',').map(str::trim).collect();
    if traces.len() > MAX_JOIN_TRACES {
        return Err(ApiError::bad_request("invalid_traces").saying(format!(
            "one join may ask about at most {MAX_JOIN_TRACES} traces; ask about a shorter window"
        )));
    }
    if let Some(long) = traces
        .iter()
        .find(|trace| trace.chars().count() > MAX_JOIN_TRACE_CHARS)
    {
        return Err(ApiError::bad_request("invalid_traces").saying(format!(
            "each trace is at most {MAX_JOIN_TRACE_CHARS} characters, and one of these is {}",
            long.chars().count()
        )));
    }
    if traces.iter().all(|trace| trace.is_empty()) {
        return Err(ApiError::bad_request("invalid_traces").saying(
            "name at least one trace to join; ?traces= is a comma-separated list of the calls the \
             window drew",
        ));
    }
    if traces.iter().any(|trace| trace.is_empty()) {
        return Err(ApiError::bad_request("invalid_traces")
            .saying("every trace must be a non-empty string, and this list has an empty entry"));
    }
    Ok(traces.into_iter().map(str::to_owned).collect())
}
/// [`journal_txn_failure`] for the join's own error type.
fn join_txn_failure(error: TxnUnavailable) -> JoinUnreadable {
    match error {
        TxnUnavailable::Refused(response) => JoinUnreadable::Refused(response),
        TxnUnavailable::Timeout => JoinUnreadable::Transport(LiveToolsError::Timeout),
        TxnUnavailable::Link(RequestError::SendTimeout | RequestError::ReplyTimeout) => {
            JoinUnreadable::Transport(LiveToolsError::Timeout)
        }
        TxnUnavailable::Link(_) => JoinUnreadable::Transport(LiveToolsError::Unavailable),
    }
}

/// Ask the device's `journal.get` over its channel, under the operator's own scope.
///
/// Not through `proxy_reply`: that path is the operator's proxied call, and it writes the audit
/// line and the live event this read must not write. The frame is built here, with a minted trace so
/// the device's journal pair for it is recognised by the relay and not drawn twice.
async fn read_journal_join(
    app: &AppState,
    device_id: &str,
    traces: &[String],
) -> Result<JoinFacts, JoinUnreadable> {
    // A registered but disconnected device is offline now; asking the channel would wait out the
    // reconnect bound before saying the same thing.
    if !app
        .channels
        .online_for(&app.principal().workspace, device_id)
    {
        return Err(JoinUnreadable::Transport(LiveToolsError::Unavailable));
    }

    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "journal.get", "arguments": { "traces": traces } },
    });
    let reply = match journal_exchange(app, device_id, request).await {
        Ok(reply) => reply,
        Err(error) => return Err(join_txn_failure(error)),
    };

    let Reply::Result(_) = reply else {
        // A JSON-RPC error is the device's answer. It is how a build that predates `journal.get`
        // says so, and the page must read that as unknown rather than as every row missing.
        return Err(JoinUnreadable::Unanswered(join_refusal(&reply)));
    };
    // MCP carries a tool-level failure inside a successful exchange: a result with `isError: true`
    // and the reason in its text. That is a refusal, not a body this console failed to parse, and
    // the text is a sentence rather than the join object.
    if tool_result(&reply)
        .and_then(|result| result.get("isError"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Err(JoinUnreadable::Unanswered("refused"));
    }
    join_facts(&reply).ok_or(JoinUnreadable::Unanswered("malformed"))
}

/// Which of the two refusals a device's JSON-RPC error is: the tool is absent, or it said no.
///
/// A build older than `journal.get` answers one of two ways: `-32601` when it does not dispatch
/// `tools/call` at all, or `-32602` with "unknown tool: journal.get" when it dispatches calls but
/// does not list this one. Both mean the machine was never able to answer; everything else — a
/// grant that does not cover the tool, a device that declined the read — is an answer that leaves
/// the question open. Both are `unknown`; only their `reason` differs.
fn join_refusal(reply: &Reply) -> &'static str {
    let names_a_missing_tool = error_message(reply).is_some_and(|message| {
        let message = message.to_ascii_lowercase();
        message.contains("unknown tool") || message.contains("no such tool")
    });
    if error_code(reply) == Some(-32601) || names_a_missing_tool {
        "unknown_tool"
    } else {
        "refused"
    }
}

/// The join object inside a `tools/call` answer's first text item, when it is one.
///
/// The device's text is a JSON object with the six facts below; every field is required, because a
/// missing `traces` or `missing` would otherwise become an empty array and the page would mark every
/// row as gone on a device that simply did not say.
fn join_facts(reply: &Reply) -> Option<JoinFacts> {
    let body: Value = serde_json::from_str(tool_text(reply)?).ok()?;
    Some(JoinFacts {
        joined: string_array(body.get("traces")?)?,
        missing: string_array(body.get("missing")?)?,
        journal: body.get("journal")?.as_bool()?,
        bounded: body.get("bounded")?.as_bool()?,
        oldest_seq: body.get("oldest_seq")?.as_u64()?,
        last_seq: body.get("last_seq")?.as_u64()?,
    })
}

/// A JSON array of strings as a `Vec<String>`, or `None` when one entry is not a string.
fn string_array(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|entry| entry.as_str().map(str::to_owned))
        .collect()
}
