//! Inbound frame dispatch: what one text frame from a device is.
//!
//! Two kinds arrive on the channel socket: answers to the console's requests (keyed by
//! envelope id), and the device's own unsolicited reports - host status, pushed journal events,
//! retention resets, service registrations - which have no id and are what the console shows
//! without asking. [`deliver`] routes an answer to its waiter and hands anything unsolicited
//! back as [`Unsolicited`] for the serve loop to store.
//!
//! The parent owns the socket and the registry; this module owns only the reading of a frame.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use summrise_protocol::{ServiceName, ServiceRegistration};

use crate::audit::parse_channel_gap_ms;

use super::{lock, Answer, Answered, Reply};

/// The two sections an unsolicited status frame may carry: the machine facts and the device's own
/// update story. Either may be absent; a frame with neither is simply not stored.
pub(super) struct Unsolicited {
    /// Whether this is the device's host status report (as opposed to a pushed journal event).
    pub(super) status: bool,
    pub(super) host: Option<serde_json::Value>,
    pub(super) update: Option<serde_json::Value>,
    /// The device's measured channel gap on the first frame after a loss, when it sent one.
    pub(super) gap_ms: Option<u64>,
    /// A pushed event from the device's own journal, relayed to the page's stream.
    pub(super) events: Option<serde_json::Value>,
    /// The range retention took from a subscription, which is not an event: it carries no journal
    /// sequence and is published as its own notice.
    pub(super) reset: Option<serde_json::Value>,
    /// The services the device registered in this frame, already validated and version-checked.
    pub(super) services: Option<Vec<ServiceName>>,
    /// The control-state version a device advertised in its status frame.
    pub(super) control_state: Option<u32>,
    /// The epoch pin the device reported applying, when it reported one.
    pub(super) epoch: Option<u64>,
    /// The revocation version a device advertised in its status frame.
    pub(super) revocation_state: Option<u32>,
    /// The revocation epoch the device reported applying, when it reported one.
    pub(super) revocation_epoch: Option<u64>,
}

/// Hand one inbound text frame to whoever is waiting for it.
///
/// Two kinds arrive on this socket: answers to the console's requests (keyed by envelope id), and the
/// device's own status reports, which have no id and are what the console shows without asking. A
/// status frame comes back to the caller to store; an answer is delivered to its waiter.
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

pub(super) fn deliver(
    pending: &Mutex<HashMap<u64, oneshot::Sender<Answer>>>,
    streams: &Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    text: &str,
) -> Option<Unsolicited> {
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("summrise-console: device sent a malformed frame: {error}");
            return None;
        }
    };
    // A pushed terminal frame is neither an answer nor a host report: it belongs to the
    // subscription it names, and a subscriber that is gone drops it (the sender is removed, so the
    // next frame is not even tried).
    if let Some(term) = value.get("term") {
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
        return None;
    }
    if let Some(event) = value.get("evt") {
        if let Some(reset) = event.get("reset") {
            return Some(Unsolicited {
                status: false,
                host: None,
                update: None,
                gap_ms: None,
                events: None,
                reset: Some(reset.clone()),
                services: None,
                control_state: None,
                epoch: None,
                revocation_state: None,
                revocation_epoch: None,
            });
        }
        return Some(Unsolicited {
            status: false,
            host: None,
            update: None,
            gap_ms: None,
            events: Some(event.clone()),
            reset: None,
            services: None,
            control_state: None,
            epoch: None,
            revocation_state: None,
            revocation_epoch: None,
        });
    }
    if value.get("id").is_none() {
        return Some(Unsolicited {
            status: true,
            host: value.get("host").cloned(),
            update: value.get("update").cloned(),
            gap_ms: parse_channel_gap_ms(value.get("channel_gap_ms")),
            events: None,
            reset: None,
            services: value.get("services").and_then(parse_services),
            control_state: value
                .get("features")
                .and_then(|features| features.get("control_state"))
                .and_then(Value::as_u64)
                .and_then(|version| u32::try_from(version).ok()),
            epoch: value.get("epoch").and_then(Value::as_u64),
            revocation_state: value
                .get("features")
                .and_then(|features| features.get("revocations"))
                .and_then(Value::as_u64)
                .and_then(|version| u32::try_from(version).ok()),
            revocation_epoch: value.get("revocation_epoch").and_then(Value::as_u64),
        });
    }
    let frame: summrise_protocol::Answer = match serde_json::from_value(value) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("summrise-console: device sent a malformed frame: {error}");
            return None;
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
    None
}

/// The services a status frame registers, or `None` when it carries none this console can read.
///
/// A registration is read whole or not at all: a malformed name, a list over the wire bound or a
/// version this build does not know is logged and refused, never half-registered. An older device
/// that sends no section is the ordinary `None`, not a failure.
fn parse_services(raw: &Value) -> Option<Vec<ServiceName>> {
    let registration: ServiceRegistration = match serde_json::from_value(raw.clone()) {
        Ok(registration) => registration,
        Err(error) => {
            eprintln!("summrise-console: device sent a malformed service registration: {error}");
            return None;
        }
    };
    if !registration.understood() {
        eprintln!(
            "summrise-console: device sent service registration version {}; this console reads {}",
            registration.v,
            summrise_protocol::SERVICE_REGISTRATION_VERSION
        );
        return None;
    }
    Some(registration.names)
}
