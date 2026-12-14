//! The serve half's entry points on a session.
//!
//! The four wrappers narrow to one implementation: [`MeshSession::serve`] with
//! an accept-everyone filter, then the cap and the peer filter as the seams a
//! deployment (or a test) needs. The loops themselves live in the sibling
//! modules; this file is the API surface on [`MeshSession`].

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use super::{Channel, MeshSession, PeerFilter, SessionError, MAX_SERVED_SESSIONS};

impl MeshSession {
    /// Serve incoming connections until the endpoint closes.
    ///
    /// This is the passive half of the session. [`MeshSession::connect`] needs
    /// both peers to be looking at the same moment; `serve` lets an idle
    /// session accept the connection a dialing peer opens, and meet a dialing
    /// peer at the relay when the direct path is dead.
    ///
    /// The direct accept loop takes one incoming connection at a time and
    /// authenticates it in its own task, so a stranger that completes the QUIC
    /// handshake and then sends nothing cannot hold the loop: it is closed at
    /// `handshake_timeout` and the next connection is authenticated
    /// independently. `handshake_timeout` covers the whole authentication: the
    /// QUIC handshake, the challenge this side issues, the hello it reads back,
    /// and the challenge and signature checks. A connection that fails any of
    /// them is closed and does not end the loop.
    ///
    /// If the session has a relay, a second task polls the broker's
    /// connect-request inbox every [`super::REQUEST_POLL_INTERVAL`]. Each request that
    /// names this peer is paired on the relay under its `session_id` and
    /// authenticated by [`RelayTlsSession::for_peer`] in its own task, so one
    /// slow pairing does not stop the accept loop or the next poll. A request
    /// this session refuses — its own key, a request that no longer verifies,
    /// a relay that refuses the session — is dropped without ending either
    /// loop.
    ///
    /// On success `handler` is called with the peer's canonical hex id and the
    /// authenticated [`Channel`], and its future is driven to completion in
    /// that connection's task. The channel is direct when the peer dialled,
    /// relayed when the peer arrived through the inbox; the handler does not
    /// branch on which. The loop keeps running as long as this future is
    /// polled; the caller stops serving by aborting the task, and an endpoint
    /// closed underneath the loop ends it with `Ok(())`. Handlers already
    /// running are their own tasks and are not cancelled with it.
    pub async fn serve<H, Fut>(
        &self,
        handshake_timeout: Duration,
        handler: H,
    ) -> Result<(), SessionError>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.serve_with_filter(handshake_timeout, Arc::new(|_| true), handler)
            .await
    }

    /// The same accept loop with a caller-supplied filter over the peer id.
    ///
    /// The filter is asked once per relay note, before the note takes a serve slot. The session
    /// adds no policy of its own: it never reads a workspace, a grant or a revocation list, and
    /// the default `serve` serves everyone. A device supplies the console's signed revocation
    /// snapshot here so a revoked requester is dropped without a slot, a pairing or a handler.
    pub async fn serve_with_filter<H, Fut>(
        &self,
        handshake_timeout: Duration,
        filter: PeerFilter,
        handler: H,
    ) -> Result<(), SessionError>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.serve_with_cap_and_filter(handshake_timeout, filter, handler, MAX_SERVED_SESSIONS)
            .await
    }

    /// The same accept loop with an explicit concurrent-session cap.
    ///
    /// The cap is a deployment knob and a test seam: a test does not need 64 live QUIC connections to
    /// observe the refusal.
    pub async fn serve_with_cap<H, Fut>(
        &self,
        handshake_timeout: Duration,
        handler: H,
        max_served: usize,
    ) -> Result<(), SessionError>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.serve_with_cap_and_filter(handshake_timeout, Arc::new(|_| true), handler, max_served)
            .await
    }

    /// [`serve_with_cap`](Self::serve_with_cap) with the peer filter of [`serve_with_filter`].
    pub async fn serve_with_cap_and_filter<H, Fut>(
        &self,
        handshake_timeout: Duration,
        filter: PeerFilter,
        handler: H,
        max_served: usize,
    ) -> Result<(), SessionError>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.serve_half()
            .serve_with_cap_and_filter(handshake_timeout, filter, handler, max_served)
            .await
    }
}
