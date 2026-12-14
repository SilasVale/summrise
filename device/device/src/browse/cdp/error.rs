//! The CDP error vocabulary.
//!
//! A pure move from `browse/cdp.rs`: [`CdpError`] is the one error type the
//! client reports, and the parent re-exports it so its path is unchanged.

use std::fmt;

/// Why a CDP operation failed. Each variant maps to one broker HTTP error in `broker.rs`.
#[derive(Debug)]
pub enum CdpError {
    /// The deadline elapsed before the matching reply arrived.
    Timeout { method: String, timeout_ms: u64 },
    /// The transport failed or the browser closed the socket.
    WebSocket(String),
    /// Chrome answered with a CDP error or an unparsable frame.
    Protocol { method: String, message: String },
    /// A single message exceeded the ceiling.
    MessageTooLarge { bytes: usize, max: usize },
}

impl fmt::Display for CdpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout { method, timeout_ms } => {
                write!(f, "CDP {method} timed out after {timeout_ms} ms")
            }
            Self::WebSocket(message) => write!(f, "CDP socket failed: {message}"),
            Self::Protocol { method, message } => write!(f, "CDP {method}: {message}"),
            Self::MessageTooLarge { bytes, max } => {
                write!(f, "CDP message of {bytes} bytes exceeds the {max} byte cap")
            }
        }
    }
}

impl std::error::Error for CdpError {}
