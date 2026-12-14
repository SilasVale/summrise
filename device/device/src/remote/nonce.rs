//! The log of admitted grant nonces, and the ceiling on it.
//!
//! A grant is a bearer, so the one thing that stops a captured frame from running twice is
//! remembering the nonce it was signed with; this module owns that memory.

use summrise_core::grant::CLOCK_SKEW_MS;

/// How many admitted nonces are remembered. One entry is 16 bytes plus a string, and the log is
/// pruned by the grant's own expiry, so this is a ceiling on a burst, not a growing history.
const NONCE_LOG_CAP: usize = 4096;

/// The unexpired grant nonces this device has already admitted.
///
/// A grant is a bearer: anyone holding a frame can present it again, and the signature will verify
/// just as it did the first time. The nonce is signed along with the rest of the grant, so the
/// device can answer "I have seen this exact grant" and refuse the second arrival; a replayer cannot
/// change the nonce without invalidating the signature.
#[derive(Clone, Debug, Default)]
pub(crate) struct NonceLog {
    /// Shared, so a cloned server (the MCP service clones one per session) sees one log.
    seen: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<(String, u64)>>>,
}

impl NonceLog {
    pub(crate) fn new() -> NonceLog {
        NonceLog::default()
    }

    /// Record one nonce; `false` when it was already admitted and its grant is still live.
    ///
    /// `expires_at_ms` is the grant's own expiry: once it passes, an admission of that grant is no
    /// longer something a replay could act on, so the entry is dropped and a nonce reused by a
    /// later grant is a new grant.
    pub(crate) fn first_use(&self, nonce: &str, expires_at_ms: u64, now_ms: i64) -> bool {
        let now = now_ms.max(0) as u64;
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // The same skew the expiry check allows: an entry stays until its grant could no longer run.
        seen.retain(|(_, expires)| expires.saturating_add(CLOCK_SKEW_MS as u64) > now);
        if seen.iter().any(|(known, _)| known == nonce) {
            return false;
        }
        if seen.len() >= NONCE_LOG_CAP {
            seen.pop_front();
        }
        seen.push_back((nonce.to_owned(), expires_at_ms));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nonce_is_admitted_once_and_forgotten_when_its_grant_expires() {
        let log = NonceLog::new();
        let expires = 10_000u64;
        assert!(log.first_use("aa", expires, 1_000), "the first use is new");
        assert!(
            !log.first_use("aa", expires, 2_000),
            "the same nonce inside its grant's life is a replay"
        );
        assert!(
            log.first_use("bb", expires, 2_000),
            "another nonce is another grant"
        );

        // Past the grant's expiry (plus the skew the expiry check allows), the entry is dropped: a
        // replay of it could no longer run, so remembering it would only grow the log.
        let later = expires + CLOCK_SKEW_MS as u64 + 1;
        assert!(
            log.first_use("aa", later, later as i64),
            "an expired grant's nonce is forgotten"
        );
    }

    #[test]
    fn a_poisoned_nonce_log_recovers_instead_of_refusing_admission() {
        let log = std::sync::Arc::new(NonceLog::new());
        let panicking = std::sync::Arc::clone(&log);
        let joined = std::thread::spawn(move || {
            let _guard = panicking.seen.lock().expect("lock before poisoning");
            panic!("poison the nonce log");
        })
        .join();
        assert!(joined.is_err());
        assert!(log.first_use("after-poison", u64::MAX, 1_000));
        assert!(!log.first_use("after-poison", u64::MAX, 1_000));
    }

    #[test]
    fn the_nonce_log_is_bounded() {
        let log = NonceLog::new();
        for index in 0..(super::NONCE_LOG_CAP + 10) {
            let nonce = format!("{index:08x}");
            assert!(log.first_use(&nonce, u64::MAX, 1_000), "{nonce}");
        }
        // The newest entries are still refused as replays; the oldest were evicted, which is the
        // documented bound: 4096 live grants is more than one console can have in flight, and an
        // evicted nonce could only be replayed by a holder of that grant inside its life.
        assert!(
            !log.first_use(
                &format!("{:08x}", super::NONCE_LOG_CAP + 9),
                u64::MAX,
                1_000
            ),
            "the newest nonce is remembered"
        );
        assert!(
            log.first_use(&format!("{:08x}", 5), u64::MAX, 1_000),
            "the oldest was evicted at the cap"
        );
    }
}
