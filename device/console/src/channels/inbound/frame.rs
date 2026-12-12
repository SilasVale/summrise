//! Parsing one inbound frame and handing it to its destination.
//!
//! [`parse`] is the one reader of the socket text; [`deliver_term`] routes a pushed terminal
//! frame to its subscription's sink; [`deliver_answer`] resolves an answer's waiter. The
//! unsolicited reports are shaped in [`super::unsolicited`], and [`super::deliver`] is the order
//! they are tried in.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use super::super::{lock, Answer, Answered, Reply};

/// Parse one text frame, logging and dropping a malformed one.
pub(super) fn parse(text: &str) -> Option<Value> {
    match serde_json::from_str(text) {
        Ok(value) => Some(value),
        Err(error) => {
            eprintln!("summrise-console: device sent a malformed frame: {error}");
            None
        }
    }
}

/// Route a pushed terminal frame to the subscription's sink.
///
/// It belongs to the subscription it names, and a subscriber that is gone drops it (the sender
/// is removed, so the next frame is not even tried).
pub(super) fn deliver_term(streams: &Mutex<HashMap<u64, mpsc::Sender<Value>>>, term: &Value) {
    if let Some(sub) = term.get("sub").and_then(Value::as_u64) {
        let mut sinks = lock(streams);
        match sinks.get(&sub) {
            Some(sink) if sink.try_send(term.clone()).is_ok() => {}
            Some(_) => {
                sinks.remove(&sub);
            }
            None => {}
        }
    }
}

/// Deliver an answer to its waiter, or log an id nobody is waiting for.
pub(super) fn deliver_answer(pending: &Mutex<HashMap<u64, oneshot::Sender<Answer>>>, value: Value) {
    let frame: summrise_protocol::Answer = match serde_json::from_value(value) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("summrise-console: device sent a malformed frame: {error}");
            return;
        }
    };

    let reply = match frame.body {
        summrise_protocol::Body::Result { result } => Reply::Result(result),
        summrise_protocol::Body::Error { error } => Reply::Error(error),
    };

    match lock(pending).remove(&frame.id) {
        Some(sender) => {
            let _ = sender.send(Ok(Answered {
                reply,
                journal_seq: frame.journal_seq,
            }));
        }
        None => {
            eprintln!(
                "summrise-console: device answered unknown request id {}",
                frame.id
            );
        }
    }
}
