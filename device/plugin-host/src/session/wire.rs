//! The session's wire types: the protocol constants, the tool shape, the session handle, its
//! waiter and the error vocabulary, split out of `session.rs`.
//!
//! [`Session`] is the handle the supervisor holds; [`PluginTool`] is one advertised tool and
//! [`SessionError`] is why a request did not produce a result. The request side and the reader
//! task stay in the parent.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncWrite;
use tokio::sync::{oneshot, Mutex as AsyncMutex};

use crate::logs::LogSink;

/// The protocol version this device asks for (design §8.2).
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// The largest stdout line the session will buffer. A plugin that writes more is malformed, and the
/// line is consumed and logged rather than kept: the cap is what stops one bad server from choosing
/// the device's memory ceiling.
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

/// One tool a plugin advertises, before its namespace is prefixed.
///
/// The annotation hints are carried as the plugin wrote them (MCP makes them optional). The default
/// the device applies when they are absent — destructive unless `destructiveHint` says otherwise —
/// is computed in one place, [`PluginTool::destructive`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginTool {
    /// The tool's own name, without the plugin's namespace.
    pub name: String,
    /// A human title, when the plugin supplied one.
    pub title: Option<String>,
    /// What the tool does, when the plugin supplied a sentence.
    pub description: Option<String>,
    /// The JSON Schema object the plugin advertises.
    pub input_schema: Value,
    /// MCP's `readOnlyHint`.
    pub read_only: Option<bool>,
    /// MCP's `destructiveHint`.
    pub destructive: Option<bool>,
    /// MCP's `idempotentHint`.
    pub idempotent: Option<bool>,
    /// MCP's `openWorldHint`.
    pub open_world: Option<bool>,
}

impl PluginTool {
    /// Whether calling this tool is destructive, by MCP's defaults (design §15.7):
    /// `destructiveHint.unwrap_or(true)`.
    ///
    /// The hints are the plugin's self-report, not an authority: `readOnlyHint` describes the tool
    /// and never removes destructiveness, so a plugin cannot downgrade the consent the device
    /// requires by claiming to be read-only. Only an explicit `destructiveHint=false` says the tool
    /// is non-destructive; an absent hint keeps MCP's destructive default.
    pub fn destructive(&self) -> bool {
        self.destructive.unwrap_or(true)
    }
}

/// One live session with one plugin child.
///
/// The constructor is generic over the transport; the type itself is not, so the supervisor can hold
/// sessions over different transports (a duplex in a test, a child's pipes in production) in one
/// map. The boxes are the type erasure, not a second implementation.
pub struct Session {
    /// The write half, or `None` after [`Session::close`]. The lock is async because a request may
    /// wait on a pipe the plugin is not reading.
    pub(super) writer: AsyncMutex<Option<Box<dyn AsyncWrite + Unpin + Send>>>,
    /// The answer each outstanding id is waiting for, with the method name for error sentences.
    pub(super) waiters: Arc<Mutex<HashMap<u64, Waiter>>>,
    /// The next id to use. MCP ids only have to be unique per connection, and one session is one
    /// connection.
    pub(super) next_id: AtomicU64,
    /// The protocol notes and the child's replies' malformed leftovers.
    pub(super) log: LogSink,
    /// Whether the peer has closed its stdout or the session was closed locally.
    pub(super) closed: Arc<AtomicBool>,
    /// The reader task. Dropping the session aborts it; the stream halves drop with it.
    pub(super) reader: tokio::task::JoinHandle<()>,
}

/// One outstanding request.
pub(super) struct Waiter {
    /// The method, so an error answer and a timeout can name what was not answered.
    pub(super) method: String,
    /// Where the answer goes. Dropping the sender is how the reader says "the peer exited".
    pub(super) answer: oneshot::Sender<Result<Value, SessionError>>,
}

/// Why one request did not produce a result.
///
/// The supervisor adds the plugin's namespace when it turns this into the sentence a caller sees; the
/// session knows the method and the stream, not which plugin owns them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionError {
    /// No answer arrived inside the caller's deadline. The waiter was removed.
    Timeout {
        /// The method that was not answered.
        method: String,
        /// The deadline the caller gave.
        timeout: Duration,
    },
    /// The plugin answered with a JSON-RPC error object.
    Rpc {
        /// The method that was answered.
        method: String,
        /// The error's code, as the plugin wrote it.
        code: i64,
        /// The error's message, as the plugin wrote it.
        message: String,
    },
    /// A `tools/call` result carried `isError: true`; the text is the plugin's own sentence.
    Tool {
        /// The concatenated text blocks, or the raw result when it was not text.
        text: String,
    },
    /// The peer closed its stdout, or the transport failed, while the session was live.
    Exited,
    /// The session was closed locally before the request could be written.
    Closed {
        /// The method that was not sent.
        method: String,
    },
    /// The plugin's answer was JSON but not the shape MCP requires.
    Protocol(String),
    /// Writing the request failed.
    Io(String),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionError::Timeout { method, timeout } => write!(
                f,
                "{method} did not answer within {} s",
                timeout.as_secs_f64()
            ),
            SessionError::Rpc {
                method,
                code,
                message,
            } => write!(f, "{method} answered JSON-RPC error {code}: {message}"),
            SessionError::Tool { text } => write!(f, "{text}"),
            SessionError::Exited => write!(f, "the plugin process exited"),
            SessionError::Closed { method } => {
                write!(f, "{method} was not sent: the plugin connection is closed")
            }
            SessionError::Protocol(detail) => {
                write!(f, "the plugin spoke the wrong protocol: {detail}")
            }
            SessionError::Io(detail) => write!(f, "the plugin connection failed: {detail}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::session::parse_tool;

    /// `readOnlyHint` and `destructiveHint` are independent plugin self-reports, and only the latter
    /// can make a tool non-destructive: a plugin cannot remove destructiveness by claiming to be
    /// read-only, because consent is the device's decision, not the plugin's.
    #[test]
    fn read_only_hint_never_downgrades_destructiveness() {
        let cases = [
            (
                json!({
                    "name": "both-true",
                    "annotations": { "readOnlyHint": true, "destructiveHint": true }
                }),
                true,
                "readOnlyHint cannot erase an explicit destructiveHint=true",
            ),
            (
                json!({
                    "name": "destructive-absent",
                    "annotations": { "readOnlyHint": true }
                }),
                true,
                "absent destructiveHint keeps the MCP default: destructive",
            ),
            (
                json!({
                    "name": "destructive-false",
                    "annotations": { "readOnlyHint": true, "destructiveHint": false }
                }),
                false,
                "destructiveHint=false is the only way a tool is non-destructive",
            ),
        ];
        for (fixture, expected, why) in cases {
            let tool = parse_tool(&fixture).expect("the fixture is a valid tool");
            assert_eq!(tool.destructive(), expected, "{why}");
        }
    }
}
