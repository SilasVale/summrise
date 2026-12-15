//! The entry's request half of the device console channel.
//!
//! The console link ([`crate::console`]) is one WebSocket the device opened: the console sends
//! frames and the device answers them. The entry door needs the opposite direction for its two
//! bootstrap calls, so this module keeps a small in-flight map on the same socket: a request is
//! assigned an id, written as an [`EntryCall`] frame, and its answer is delivered back to the
//! waiting caller by [`reply::deliver_reply`].
//!
//! **Bounded, correlated, and never trusted by position.** At most [`link::MAX_IN_FLIGHT`] calls wait at
//! once, every waiter is keyed by the id it wrote, an answer for an id nobody waits for is dropped,
//! and a call that waits longer than [`link::REPLY_TIMEOUT`] gives up and forgets its id - so a late
//! answer cannot reach a later request.
//!
//! The link is installed by the serve loop that owns the socket, per process (one device has one
//! console link); with no link installed, an entry call is simply unavailable.
//!
//! The module is split by the door's three boundaries: [`link`] owns the socket writer and the
//! correlated tables, [`stream`] the long-lived reads beside them, and [`reply`] the one-shot
//! answer delivery.

mod link;
mod reply;
mod stream;

pub(crate) use link::{install, EntryLink, LinkedControlPlane};
pub(crate) use reply::deliver_reply;
pub(crate) use stream::{deliver_stream, stream_open, StreamFail, StreamUp};
// The channel capacity is read by the upstream tests and, since C5a-S3, by the mesh stream
// source in production (`entry::upstream::MeshStreamSource` bounds its delivery channel by the
// same slots rule), so the re-export is unconditional and the constant stays stream's own.
pub(crate) use stream::STREAM_CHANNEL_SLOTS;

#[cfg(test)]
mod tests;
