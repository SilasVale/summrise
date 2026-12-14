//! The bounded replay log: the seen holder proofs and the two caps that bound them.
//!
//! Split from `principal.rs` (third cut, second half). `super::*` brings the parent imports.

use super::*;

/// The most admitted holder proofs remembered. Same ceiling as the grant nonce log.
const REPLAY_LOG_CAP: usize = 4096;

/// The entry door's own ceiling: the brief's 8192, for the one door that serves a browser.
pub(crate) const ENTRY_REPLAY_CAP: usize = 8192;

/// One remembered proof: its `(holder, nonce)` key and the time its entry can be forgotten.
type SeenProof = ((String, String), u64);

/// Single-use holder proofs, keyed by `(holder, proof nonce)`, shared across cloned servers.
///
/// A proof is bound to a request, so an exact replay would run that request twice. The entry is
/// kept until the proof's issue time plus two skews, after which no fresh proof with that timestamp
/// could be admitted anyway (§5 step 10), so forgetting it cannot open a window.
#[derive(Clone, Debug)]
pub(crate) struct ReplayLog {
    seen: Arc<Mutex<VecDeque<SeenProof>>>,
    /// How many proofs this log remembers before the oldest is forgotten.
    capacity: usize,
}

impl Default for ReplayLog {
    fn default() -> Self {
        Self::with_capacity(REPLAY_LOG_CAP)
    }
}

impl ReplayLog {
    pub(crate) fn new() -> ReplayLog {
        ReplayLog::default()
    }

    /// A log with a caller-chosen bound (the entry door uses [`ENTRY_REPLAY_CAP`]).
    pub(crate) fn with_capacity(capacity: usize) -> ReplayLog {
        ReplayLog {
            seen: Arc::default(),
            capacity: capacity.max(1),
        }
    }

    /// Record one proof; `false` when that holder nonce is still remembered.
    pub(crate) fn first_use(
        &self,
        holder: &str,
        nonce: &str,
        issued_at_ms: u64,
        now_ms: u64,
    ) -> bool {
        let keep_until = issued_at_ms.saturating_add(2 * CLOCK_SKEW_MS as u64);
        let mut seen = self.seen.lock().expect("the principal replay log");
        seen.retain(|(_, expires)| *expires > now_ms);
        let key = (holder.to_owned(), nonce.to_owned());
        if seen.iter().any(|(known, _)| *known == key) {
            return false;
        }
        if seen.len() >= self.capacity {
            seen.pop_front();
        }
        seen.push_back((key, keep_until));
        true
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.seen.lock().expect("the principal replay log").len()
    }
}
