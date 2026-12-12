//! The types one device channel carries between its socket loop and its callers.
//!
//! Extracted from `channels.rs` as the next cut of splitting that module. The answer a device
//! gives back is a [`Reply`] or a [`RequestError`]; a caller waiting on it is a [`Pending`] entry
//! keyed by the envelope id; the socket loop drains [`Outbound`] commands and hands pumped
//! [`PumpItem`]s back; [`OpenChannel`] is what the serving task keeps while its socket is live.
//!
//! The registry and the loop that owns these values stay in [`super`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use summrise_protocol::{EntryReply, EntryStreamFrame};

/// What a device can answer a proxied request with.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    /// The device's `result` value.
    Result(Value),
    /// The device's `error` value.
    Error(Value),
}

/// Why a device exchange ended without an answer.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum RequestError {
    /// No live channel for this device; nothing was written, so a retry is safe.
    Offline,
    /// The channel failed during or after writing the frame, so delivery is uncertain. The device
    /// may have executed the request; a blind retry could execute it twice.
    Disconnected,
    /// The device's outbound queue or in-flight cap is full; nothing was written.
    Busy,
    /// The socket did not accept the frame inside [`SEND_TIMEOUT`]; the channel was closed.
    SendTimeout,
    /// The socket accepted the frame, but the device did not answer inside [`REPLY_TIMEOUT`].
    ///
    /// Without this bound the operator's request waits forever behind a device that took the frame
    /// and stopped working — the canary hit exactly that: an `/mcp` call that never returned while
    /// the device's process was wedged. The device may still be working on it, so a blind retry
    /// could execute the request twice; the answer says so rather than pretending it failed cleanly.
    ReplyTimeout,
}

/// The answer a waiter receives: the device's reply, or the reason it will never arrive.
/// One machine answer, with the position it names for this call's outcome half.
///
/// The device puts the journal `seq` on the frame (never inside the JSON-RPC body, which an MCP
/// client sees). The console's proxied path writes it on its audit line, so a row can be read back
/// from the machine by its own sequence instead of guessed from two clocks.
#[derive(Debug)]
pub(crate) struct Answered {
    pub(crate) reply: Reply,
    /// The machine journal's `seq` for the outcome half, when the device named one.
    pub(crate) journal_seq: Option<u64>,
}

pub(super) type Answer = Result<Answered, RequestError>;

/// A frame queued for the socket.
pub(super) enum Outbound {
    Text {
        id: u64,
        frame: String,
        /// Completed once the socket accepts the frame, with the transport error if it does not.
        accepted: oneshot::Sender<Result<(), RequestError>>,
    },
    /// A control-only fact: no correlation id, no pending waiter, no answer expected.
    Control {
        frame: String,
    },
    Close(&'static str),
}

/// The requests waiting for an answer, keyed by the envelope id.
pub(super) type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Answer>>>>;

/// The receiver half a serving task keeps while its socket is live.
pub(super) struct OpenChannel {
    pub(super) generation: u64,
    pub(super) commands: mpsc::Receiver<Outbound>,
    pub(super) pending: Pending,
}

/// One item the stream pump carries from a spawned stream task to the serve loop: a downstream
/// frame under its call's frame id, or the one unary reply an unopened stream answers.
pub(crate) enum PumpItem {
    Stream(EntryStreamFrame),
    Reply(summrise_protocol::EntryReply),
}
