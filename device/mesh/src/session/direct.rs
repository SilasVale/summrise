//! The direct attempt of a connect: who dials, who accepts, and how long each candidate gets.
//!
//! The role is computed from the two public keys, never raced: the higher key is
//! the QUIC/TLS client and dials every candidate the rendezvous returned; the
//! lower key is the server and accepts, verifying the dialer's hello. The punch
//! deadline is split across the candidates still to try.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use crate::endpoint::{EndpointError, PeerSession};
use crate::hello::PublicKey;

use super::connect::{candidate_slice_ms, Clock};
use super::MeshSession;

/// What one direct attempt produced.
pub(super) enum DirectAttempt {
    /// Boxed: `PeerSession` grew with the hello's binding, and the other variants carry nothing.
    Open(Box<PeerSession>),
    Failed,
    TimedOut,
}

impl MeshSession {
    /// Try the direct path, under the deadline `Path` set.
    ///
    /// The role is a function of the two keys, not of who called first: the
    /// higher key is the QUIC/TLS client and dials the candidates; the lower
    /// key is the server and accepts, verifying the dialer's hello. A caller
    /// that talks to the peer's serve half ([`MeshSession::connect_as_client`])
    /// always dials, so its connection cannot be taken by a pending
    /// key-ordered accept on the peer.
    ///
    /// [`MeshSession::connect_as_client`]: super::MeshSession::connect_as_client
    pub(super) async fn try_direct(
        &self,
        peer_key: &PublicKey,
        peer_id: &str,
        candidates: &[SocketAddr],
        deadline_ms: u64,
        clock: &Clock,
        as_client: bool,
    ) -> DirectAttempt {
        if as_client || self.identity.public_bytes() > *peer_key {
            self.dial(peer_key, candidates, deadline_ms, clock).await
        } else {
            self.accept_direct(peer_key, peer_id, deadline_ms, clock)
                .await
        }
    }

    /// Dial each candidate in the peer's published order.
    ///
    /// The punch deadline is split across the candidates still to try: an
    /// equal share each, never less than [`MIN_CANDIDATE_SLICE_MS`]. A
    /// blackholed address spends its own slice and no more, so the live
    /// candidate after it still gets a chance to answer. Every candidate is
    /// tried even when the floor has carried the attempt past the path's
    /// deadline; only after the last slice does the session report a timeout.
    /// A fast refusal of every candidate is `Failed`.
    async fn dial(
        &self,
        peer_key: &PublicKey,
        candidates: &[SocketAddr],
        deadline_ms: u64,
        clock: &Clock,
    ) -> DirectAttempt {
        let my_id = self.identity.public_hex();
        let total = candidates.len();
        if deadline_ms.saturating_sub(clock.now()) == 0 {
            return DirectAttempt::TimedOut;
        }
        for (index, candidate) in candidates.iter().enumerate() {
            let remaining_ms = deadline_ms.saturating_sub(clock.now());
            // The floor in `candidate_slice_ms` may carry one slice past the punch budget, but a
            // thousand candidates (a hostile registration) must not: once the deadline has passed,
            // every further candidate is a handshake nobody is waiting for.
            if remaining_ms == 0 {
                return DirectAttempt::TimedOut;
            }
            let candidates_left = total - index;
            let slice_ms = candidate_slice_ms(remaining_ms, candidates_left);
            let attempt = tokio::time::timeout(
                Duration::from_millis(slice_ms),
                self.endpoint
                    .connect_authenticated(*candidate, Some(*peer_key), &my_id),
            )
            .await;
            match attempt {
                Ok(Ok(session)) => return DirectAttempt::Open(Box::new(session)),
                // This candidate's slice expired. Move to the next one; the
                // whole punch has not timed out until every slice is spent.
                Err(_) => continue,
                Ok(Err(_)) => continue,
            }
        }
        if clock.now() >= deadline_ms {
            DirectAttempt::TimedOut
        } else {
            DirectAttempt::Failed
        }
    }

    /// Wait for the dialer's authenticated QUIC session, under the same
    /// deadline. A refused stranger does not end the wait for the real peer.
    async fn accept_direct(
        &self,
        peer_key: &PublicKey,
        peer_id: &str,
        deadline_ms: u64,
        clock: &Clock,
    ) -> DirectAttempt {
        let resolver = HashMap::from([(peer_id.to_owned(), *peer_key)]);
        loop {
            let remaining = deadline_ms.saturating_sub(clock.now());
            if remaining == 0 {
                return DirectAttempt::TimedOut;
            }
            let attempt = tokio::time::timeout(
                Duration::from_millis(remaining),
                self.endpoint.accept_authenticated(&resolver),
            )
            .await;
            match attempt {
                Err(_) => return DirectAttempt::TimedOut,
                Ok(Ok(session)) => {
                    if session.peer() == *peer_key && session.hello().peer_id_hex == peer_id {
                        return DirectAttempt::Open(Box::new(session));
                    }
                }
                // A closed endpoint cannot accept again; yielding to the
                // path turns it into the fallback instead of a busy loop.
                Ok(Err(EndpointError::Closed)) => return DirectAttempt::Failed,
                Ok(Err(_)) => continue,
            }
        }
    }
}
