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

pub(crate) use link::{install, EntryLink};
pub(crate) use reply::deliver_reply;
pub(crate) use stream::{deliver_stream, StreamUp};
// S2 removed the terminal handler's console fallback, so `stream_open` has no production caller;
// the console link's own tests still open a stream through it until S5 P4 retires the module.
#[cfg(test)]
pub(crate) use stream::stream_open;
// S2: `StreamFail` and `STREAM_CHANNEL_SLOTS` now live in `entry::upstream` and are re-exported
// by `console_entry::stream` for the console link's own modules; S5 P4 retires the link and the
// re-export with it.

#[cfg(test)]
mod tests;
