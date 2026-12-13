//! The MCP stdio session (design §8.2): one plugin child, newline-delimited JSON-RPC 2.0.
//!
//! The session is deliberately generic over its transport: `tokio::io::duplex` in the tests, the
//! child's stdout/stdin in production. That is the whole difference between the two, so the protocol
//! behaviour — ids, timeouts, malformed lines, a peer that dies mid-call — is proven without
//! spawning a process, and production runs the same code the tests ran.
//!
//! One reader task owns the stream's read half and routes answers by id; requests are written under
//! a write lock and wait on a `oneshot` bounded by the caller's timeout. A timeout removes its
//! waiter, so a late answer is logged as unknown rather than delivered to the next request. A peer
//! that closes its stdout fails every waiter with [`SessionError::Exited`] rather than leaving a call
//! blocked until its 120 s deadline: "the plugin died" is an immediate answer, not a hang.
//!
//! Protocol notes and malformed lines go to the plugin's [`LogSink`]; valid stdout is not logged,
//! because it is JSON-RPC the session consumes and a log that repeats every frame is not read.

mod reader;
mod request;
mod tool;
mod wire;

use tool::{parse_tool, text_of};
pub use wire::{PluginTool, Session, SessionError, MAX_LINE_BYTES, PROTOCOL_VERSION};

#[cfg(test)]
mod tests;
