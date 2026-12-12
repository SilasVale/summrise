//! Reading a `txn.begin` answer: whether the device offers the transaction tools, which record
//! already holds the slot, the id it minted, or its own refusal sentence.
//!
//! Split from `http.rs` (R1 seventh cut). The transaction bookkeeping that acts on these answers
//! (`begin_console_txn`, `console_exchange`) stays in the parent; this module owns only the
//! interpretation of the reply. Its reach into the rest of the parent is read-only: the generic
//! Reply readers (`reply.rs`) and the error type that renders a refusal (`ApiError`).

use axum::response::{IntoResponse, Response};
use serde_json::Value;

use crate::channels::Reply;

use super::reply::{tool_result, tool_text};
use super::ApiError;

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
