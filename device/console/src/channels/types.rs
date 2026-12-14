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
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use summrise_protocol::EntryStreamFrame;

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

/// How long a request waits for a channel to exist before it is refused as retryable.
pub(crate) const RECONNECT_WAIT: Duration = Duration::from_secs(2);

/// How many outbound frames may wait for one device's socket.
pub(crate) const CHANNEL_CAPACITY: usize = 64;

/// What one inbound text frame was: intercepted by the entry door, or left to the answer parser.
pub(crate) enum EntryIngress {
    Handled,
    PassThrough,
}

/// One open stream's registration on this channel: the feed its upstream frames ask, and the
/// cursor it opened at.
///
/// This map is the N3 same-shape table's passthrough half (ruling C2): this slice only inserts
/// what the request already validated; the table's implementation and lookups are N3's.
pub(crate) struct StreamRegistration {
    pub(crate) feed_key: Option<crate::entry::FeedKey>,
    /// Read by the N3 registry slice, not here: N2 registers the validated value unchanged.
    #[allow(dead_code)]
    pub(crate) cursor: Option<u64>,
}

/// How many requests may be in flight for one device, counting the wait for a channel.
pub(crate) const MAX_IN_FLIGHT_PER_DEVICE: usize = 32;

/// How long one socket has to accept a frame before the channel is treated as wedged.
pub(crate) const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a device has to answer a frame the socket accepted.
///
/// The console is the operator's proxy, not the device's execution host: a device busy with a PTY or
/// a slow disk must not hang the operator's request for ever. Thirty seconds is the design's bound on
/// the proxied call; the answer is a 504 that says the device may still be working.
pub(crate) const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// Why a follow on a device's channel was refused before it could reach the device.
///
/// `Copy + Eq` so Task 8 can match it in a handler and map only the workspace arm to
/// `WS_STREAM_DENIED`; neither arm ever carries an owner id or a frame body.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum StreamDenied {
    /// The calling workspace does not own the device. The code is the wire code, nothing else.
    WorkspaceDenied(&'static str),
    /// The channel could not serve the follow for an existing transport reason.
    Request(RequestError),
}
