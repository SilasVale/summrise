//! The terminal stream's slots, constants and session-id shape, split out of `terminal_stream.rs`.
//!
//! [`StreamSlot`] is one of the process-wide [`MAX_TERMINAL_STREAMS`] slots a stream holds for its
//! life, the two timing constants bound one parked read, and [`as_session_id`] refuses an id the
//! console would never have produced. The handler and the subscription pump stay in the parent.

use super::*;

/// Whether a device-supplied id is one shape an id may have: a path segment, not a path.
///
/// The page encodes ids into its own request paths, but the console is the one holding the
/// credential, so it refuses what it would never have produced: `session-3`, `5F61…` and the like.
pub(super) fn as_session_id(raw: &str) -> Option<&str> {
    let valid = !raw.is_empty()
        && raw.len() <= 64
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    valid.then_some(raw)
}

/// How many terminal streams one console carries at once.
///
/// A stream is a parked `terminal.read` and one HTTP connection; the cap is what keeps a page that
/// reloads in a loop, or a dozen browser tabs, from parking a hundred device reads at once.
pub(crate) const MAX_TERMINAL_STREAMS: usize = 64;

/// How long one stream's device read parks before its answer comes back empty.
///
/// It has to fit inside [`crate::channels::REPLY_TIMEOUT`] (30 s) or every quiet stream would turn
/// into a 504 the moment the device went quiet; 20 s leaves the channel time to answer.
pub(super) const TERMINAL_STREAM_WAIT_MS: u64 = 20_000;

/// The pause between reads for a device older than `wait_ms`.
///
/// A read with no wait returns whatever is buffered and returns at once, so a stream against such a
/// device would spin; this is the page's old 250 ms poll, tightened because the console — not a
/// browser over a WAN — is the caller.
pub(super) const TERMINAL_STREAM_GAP: Duration = Duration::from_millis(120);

/// The live terminal streams, process-wide. A slot is held by the stream itself and released when
/// the client disconnects or the session ends.
static TERMINAL_STREAMS: AtomicUsize = AtomicUsize::new(0);

/// A slot in the stream pool, released on drop.
pub(super) struct StreamSlot;

impl StreamSlot {
    pub(super) fn acquire() -> Option<Self> {
        let previous = TERMINAL_STREAMS.fetch_add(1, Ordering::SeqCst);
        if previous < MAX_TERMINAL_STREAMS {
            Some(Self)
        } else {
            TERMINAL_STREAMS.fetch_sub(1, Ordering::SeqCst);
            None
        }
    }
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        TERMINAL_STREAMS.fetch_sub(1, Ordering::SeqCst);
    }
}
