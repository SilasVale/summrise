//! Inbound frame dispatch: what one text frame from a device is.
//!
//! Two kinds arrive on the channel socket: answers to the console's requests (keyed by
//! envelope id), and the device's own unsolicited reports - host status, pushed journal events,
//! retention resets, service registrations - which have no id and are what the console shows
//! without asking. [`deliver`] routes an answer to its waiter and hands anything unsolicited
//! back as [`Unsolicited`] for the serve loop to store; the parsing of a frame and the shaping
//! of a status report live in [`frame`] and [`unsolicited`].
//!
//! The parent owns the socket and the registry; this module owns only the reading of a frame.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use super::Answer;

mod frame;
mod unsolicited;

pub(super) use unsolicited::Unsolicited;

/// Hand one inbound text frame to whoever is waiting for it.
///
/// Two kinds arrive on this socket: answers to the console's requests (keyed by envelope id), and the
/// device's own status reports, which have no id and are what the console shows without asking. A
/// status frame comes back to the caller to store; an answer is delivered to its waiter.
pub(super) fn deliver(
    pending: &Mutex<HashMap<u64, oneshot::Sender<Answer>>>,
    streams: &Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    text: &str,
) -> Option<Unsolicited> {
    let value = frame::parse(text)?;
    // A pushed terminal frame is neither an answer nor a host report: it belongs to the
    // subscription it names, and a subscriber that is gone drops it.
    if let Some(term) = value.get("term") {
        frame::deliver_term(streams, term);
        return None;
    }
    if let Some(unsolicited) = Unsolicited::from_value(&value) {
        return Some(unsolicited);
    }
    frame::deliver_answer(pending, value);
    None
}

/// The `target` query parameter a stream request named, if any: the hub key the upstream
/// receive arm asks. The value is registered exactly as sent; the N3 registry owns its meaning.
pub(super) fn query_target(body: &Value) -> Option<String> {
    body.get("query")
        .and_then(Value::as_str)?
        .split('&')
        .find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name == "target" && !value.is_empty()).then(|| value.to_owned())
        })
}
