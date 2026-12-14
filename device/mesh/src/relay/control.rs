//! The relay's pairing vocabulary: the control messages and the error type.
//!
//! [`PairRequest`] and [`PairReply`] are the only JSON the relay parses; they
//! name a session and carry no user data. [`RelayError`] is the shared error
//! vocabulary of the pairing protocol and the transport, reused by the client,
//! the server and the wire helpers.
//!
//! Visibility note (a pure move from `relay.rs`): [`RelayError`] is
//! re-exported by the parent module (and from `lib.rs`), while the message
//! types and the reply reasons are `pub(super)` for the sibling modules that
//! speak the protocol.

use std::io;

use serde::{Deserialize, Serialize};

/// The reply reason for a session that is already paired.
pub(super) const REASON_BUSY: &str = "session busy";

/// The reply reason for a first client whose wait expired.
pub(super) const REASON_TIMEOUT: &str = "pair timeout";

/// The reply reason for a session id the relay cannot use.
pub(super) const REASON_BAD_SESSION: &str = "bad session";

/// Why a relay operation failed.
#[derive(Debug)]
pub enum RelayError {
    /// The TCP transport failed.
    Io(io::ErrorKind),
    /// The pairing control message was not the expected JSON or did not
    /// arrive at all.
    MalformedHandshake(String),
    /// The session id is empty or longer than [`MAX_SESSION_ID_BYTES`](super::MAX_SESSION_ID_BYTES).
    BadSessionId(String),
    /// Another pair already owns this session id.
    SessionBusy,
    /// The first client waited past the pair timeout.
    PairTimeout,
    /// The relay refused for a reason this client does not interpret.
    Refused(String),
}

impl std::fmt::Display for RelayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(kind) => write!(f, "the relay transport failed: {kind:?}"),
            Self::MalformedHandshake(message) => {
                write!(f, "not a relay pairing message: {message}")
            }
            Self::BadSessionId(message) => write!(f, "not a relay session id: {message}"),
            Self::SessionBusy => f.write_str("the relay session is already in use"),
            Self::PairTimeout => f.write_str("the relay pair timed out"),
            Self::Refused(reason) => write!(f, "the relay refused: {reason}"),
        }
    }
}

impl std::error::Error for RelayError {}

impl From<io::Error> for RelayError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// The pairing request a client sends first.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct PairRequest {
    pub(super) session: String,
}

/// The relay's answer to a pairing request.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct PairReply {
    pub(super) ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<String>,
}
