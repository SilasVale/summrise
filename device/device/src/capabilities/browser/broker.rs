//! The browse broker adapter: the device side of the optional Rust browse broker.
//!
//! Split into `client` (wire protocol and launch handshake), `supervisor` (the child,
//! its HTTP surface, health and session bookkeeping) and `tests`.

// ---------------------------------------------------------------------------
// Browse broker adapter (round 36, lane B)
//
// The broker is lane A's process; this half only speaks the HTTP contract in
// `browse-rust-taskbook.md` §2. Everything below is behind `SUMMRISE_BROWSE_BROKER`, whose default
// `off` leaves the CDP path above byte-for-byte in control. `shadow` warms the broker and reports
// its health without moving a tool; `on` maps the same `browser.*` names and response shapes onto
// the loopback endpoints. No tool name is added or removed.
// ---------------------------------------------------------------------------

use super::*;

mod client;
mod sessions;
mod supervisor;
#[cfg(test)]
mod tests;
mod transport;

pub(in crate::capabilities::browser) use supervisor::BrokerSupervisor;
pub use supervisor::{BrowseHealth, BrowseMode};
