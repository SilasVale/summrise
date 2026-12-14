//! The frame driver's error: every variant is a labelled degradation input.
//!
//! Split from `ops_frames.rs` by cluster.

use std::fmt;

/// What failed in the CDP driver. Each variant is a labelled degradation input, not a silent error.
#[derive(Debug)]
#[allow(dead_code)]
pub enum FrameError {
    WebSocket(String),
    Protocol(String),
    Timeout {
        method: &'static str,
        timeout_ms: u64,
    },
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WebSocket(message) => write!(f, "frame websocket: {message}"),
            Self::Protocol(message) => write!(f, "frame protocol: {message}"),
            Self::Timeout { method, timeout_ms } => {
                write!(f, "frame {method} timed out after {timeout_ms} ms")
            }
        }
    }
}

impl std::error::Error for FrameError {}
