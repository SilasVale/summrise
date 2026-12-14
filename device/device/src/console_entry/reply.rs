//! The reply half of the entry door: correlated answers with a per-operation size cap.

use summrise_protocol::{
    EntryReply, ENTRY_OP_HTTP_REQUEST, MAX_ENTRY_BODY_BYTES, MAX_ENTRY_HTTP_REPLY_BYTES,
};

use super::link::{cell, EntryLink};

/// Route one inbound text as an entry reply; `true` when it was one.
///
/// An answer for an id nobody waits for is dropped: a stale or hostile frame must never reach a
/// different request.
pub(crate) fn deliver_reply(text: &str) -> bool {
    let link = cell().clone();
    deliver_reply_over(link.as_ref(), text)
}

/// The body of [`deliver_reply`] over a named link (or none), shared with its tests so a test
/// that owns its link is never thrown by another test installing the process link mid-run.
pub(super) fn deliver_reply_over(link: Option<&EntryLink>, text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    let Some(reply) = value.get("entry_reply") else {
        return false;
    };
    let Some(id) = value.get("id").and_then(serde_json::Value::as_u64) else {
        return true;
    };
    // The waiter this id names carries its operation (registered in `call` under the same id),
    // so the reply cap below is chosen by that op. An id nobody waits for is dropped whole: with
    // no waiter there is no op to identify and nobody to deliver to.
    let waiter = link.and_then(|link| {
        link.pending
            .lock()
            .expect("the entry tables")
            .pending
            .remove(&id)
    });
    let Some(waiter) = waiter else {
        return true;
    };
    let mut reply = serde_json::from_value::<EntryReply>(reply.clone())
        .unwrap_or_else(|_| EntryReply::refused("malformed"));
    // Per-op reply bound (Lead R2 / B2): bootstrap replies keep the 64KiB wire cap, an
    // `http.request` reply may carry up to the 8MiB http reply cap. A body over its op's cap is
    // refused whole rather than buffered into the entry's small state. The op is the registered
    // one above - never inferred from the reply length.
    let cap = if waiter.op == ENTRY_OP_HTTP_REQUEST {
        MAX_ENTRY_HTTP_REPLY_BYTES
    } else {
        MAX_ENTRY_BODY_BYTES
    };
    if serde_json::to_vec(&reply.body).map_or(true, |body| body.len() > cap) {
        reply = EntryReply::refused("malformed");
    }
    let _ = waiter.sender.send(reply);
    true
}
