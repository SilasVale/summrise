//! The browse broker's CDP client: one WebSocket, id-correlated replies, hard deadlines.
//!
//! This mirrors the protocol half of `capabilities/browser.rs` but is deliberately a separate,
//! smaller client: the broker owns one browser-level connection and drives every context through
//! flattened CDP sessions (`Target.attachToTarget` with `flatten: true`). Every command carries an
//! id and an outer `tokio::time::timeout`, so a hung renderer can never hold a broker request past
//! its deadline. The timeout is a whole round trip, not one socket read.

#[cfg(test)]
use futures_util::{SinkExt, StreamExt};
#[cfg(test)]
use serde_json::json;
#[cfg(test)]
use std::time::Duration;
#[cfg(test)]
use tokio_tungstenite::tungstenite::Message;

mod client;
mod error;
mod parse;
mod types;

pub use client::CdpClient;
pub use error::CdpError;
use parse::{nested_opt_string, nested_string, parse_box, string_field};
pub use types::{AxBox, AxNode, EvalValue, NavigateResult};

/// Screenshots are large; the JSON envelope still has a hard ceiling.
pub const CDP_MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// Events buffered while one command is in flight; the queue is not a memory leak.
const MAX_BUFFERED_EVENTS: usize = 64;

#[cfg(test)]
mod tests;
