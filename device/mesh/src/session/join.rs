//! Joining the mesh: binding the endpoint, publishing the initial
//! candidates, and keeping the registration fresh.
//!
//! Visibility note (a pure move from `session.rs`): the `join`/`path`/
//! `serve_half` methods stay on [`MeshSession`](super::MeshSession); the
//! local-candidate fallback helpers only the join uses live in
//! [`super::candidates`]. Bodies unchanged.

use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::Duration;

use summrise_core::mesh::{Path, PathState};

use super::brokers::{register_everywhere, BrokerSet};
use super::candidates::push_local_fallback;
use super::{
    MeshConfig, MeshSession, ServeHalf, SessionError, REGISTRATION_REFRESH_MS, REGISTRATION_TTL_MS,
    STABLE_WINDOW_MS, STUN_TIMEOUT,
};
use crate::endpoint::{EndpointError, MeshEndpoint};
use crate::keys::Identity;
use crate::rendezvous::{self, Candidate, CandidateKind, Rendezvous};

impl MeshSession {
    /// Join the mesh: bind the endpoint, publish the candidates, and keep the
    /// registration fresh in the background.
    ///
    /// The join fails if the endpoint cannot bind or the broker refuses the
    /// first registration. A failed welcome is not retried behind the caller's
    /// back: without a registration this session cannot be found.
    ///
    /// The published candidates are the bound UDP address when it is
    /// specified, plus the address the configured STUN reflector saw when it
    /// differs. An unspecified bind is never published: with a reflector its
    /// reflection is the candidate, and a silent reflector falls back to the
    /// local address the kernel would use to reach it. Without a reflector, a
    /// wildcard bind publishes nothing. The reflector is asked on the same
    /// socket quinn takes over, and one that does not answer is logged and
    /// skipped, never fatal. See the module docs.
    pub async fn join(identity: Identity, config: MeshConfig) -> Result<Self, SessionError> {
        Self::join_inner(
            identity,
            config,
            REGISTRATION_TTL_MS,
            REGISTRATION_REFRESH_MS,
            true,
        )
        .await
    }

    /// Join with an explicit registration ttl and refresh period.
    ///
    /// [`MeshSession::join`] uses [`REGISTRATION_TTL_MS`] and
    /// [`REGISTRATION_REFRESH_MS`]. A deployment whose NAT mapping is short
    /// lived can publish a shorter ttl; the refresh task re-signs every
    /// `refresh_ms`, so `refresh_ms` must be shorter than `ttl_ms` or the
    /// registration lapses between refreshes.
    pub async fn join_with_ttl(
        identity: Identity,
        config: MeshConfig,
        ttl_ms: u64,
        refresh_ms: u64,
    ) -> Result<Self, SessionError> {
        Self::join_inner(identity, config, ttl_ms, refresh_ms, true).await
    }

    /// Join the mesh as a **client-only** session: bind an endpoint, look peers up, dial them and
    /// leave relay connect notes like any session, but publish **no registration** under this
    /// identity and start no refresh task.
    ///
    /// A device runs exactly one served session (the one `mesh::run` joins and serves). The broker
    /// indexes registrations by peer id, and a later `POST /register` *replaces* the earlier
    /// entry, so a second full join under the same identity would replace the device's served
    /// endpoint with this session's UDP port — an endpoint no serve loop accepts on — and every
    /// peer that looked the device up would reach nothing. Outbound-only sessions (the hostless
    /// transport's dial pool) use this entry point so they never disturb the served registration.
    ///
    /// Lookup and relay-note signing need only the identity and the broker set, not a published
    /// registration, so they work on a client-only session unchanged.
    pub async fn join_client(identity: Identity, config: MeshConfig) -> Result<Self, SessionError> {
        Self::join_inner(
            identity,
            config,
            REGISTRATION_TTL_MS,
            REGISTRATION_REFRESH_MS,
            false,
        )
        .await
    }

    async fn join_inner(
        identity: Identity,
        config: MeshConfig,
        ttl_ms: u64,
        refresh_ms: u64,
        publish: bool,
    ) -> Result<Self, SessionError> {
        // A set with no broker, too many endpoints or a duplicate origin is an
        // operator fact to fix before anything binds, not a condition to retry.
        config.validate().map_err(SessionError::Rendezvous)?;
        // **THE BROKER REFUSES A LONGER TTL**, so a caller that asks for one would get a generic 400 at the
        // first welcome. Clamping here registers for the maximum the broker allows instead: the refresh
        // task still runs at `refresh_ms`, and no deployment silently lapses.
        let ttl_ms = ttl_ms.min(crate::broker::MAX_REGISTRATION_TTL_MS);
        // A server endpoint also dials: quinn's `connect_with` takes the client
        // configuration per connection, so one UDP socket both accepts the
        // direct handshake and opens the outbound one the role chooses.
        //
        // The socket is bound here, not inside `MeshEndpoint::server`, because
        // the STUN exchange must run on the very socket quinn will own: a NAT
        // mapping belongs to a 5-tuple, and a reflection asked on any other
        // socket names a port QUIC is not listening on.
        let socket = std::net::UdpSocket::bind(config.bind).map_err(EndpointError::from)?;
        // The exchange below is blocking; a freshly bound socket is already in
        // blocking mode, but say so instead of relying on a default.
        socket.set_nonblocking(false).map_err(EndpointError::from)?;
        let bound = socket.local_addr().map_err(EndpointError::from)?;
        // A client-only session publishes nothing: skip the STUN reflection and candidate
        // computation it would never register.
        let mut candidates = Vec::new();
        if publish {
            // An unspecified address is not a candidate: no peer can dial
            // `0.0.0.0` or `[::]`. A specified bind is the first candidate.
            let unspecified = bound.ip().is_unspecified();
            if !unspecified {
                candidates.push(Candidate::new(
                    CandidateKind::Udp,
                    bound.to_string(),
                    rendezvous::now_ms(),
                ));
            }
            if let Some(server) = config.stun_server {
                let reflected = match crate::stun::query_blocking(&socket, server, STUN_TIMEOUT) {
                    Ok(reflected) => Some(reflected),
                    // A dead or silent reflector costs the direct path, not the
                    // session. One line, then the best local candidate we have.
                    Err(error) => {
                        eprintln!(
                            "summrise-mesh: the STUN server {server} did not answer ({error}); \
                         continuing without a reflection"
                        );
                        None
                    }
                };
                match reflected {
                    Some(reflected) if !reflected.ip().is_unspecified() && reflected != bound => {
                        candidates.push(Candidate::new(
                            CandidateKind::Udp,
                            reflected.to_string(),
                            rendezvous::now_ms(),
                        ));
                    }
                    Some(reflected) if reflected.ip().is_unspecified() => {
                        eprintln!(
                            "summrise-mesh: the STUN server {server} reported an unspecified \
                         address; ignoring it"
                        );
                        if unspecified {
                            push_local_fallback(&mut candidates, bound, server);
                        }
                    }
                    // A reflection equal to a specified bound address says nothing
                    // new; an unspecified bind never equals a usable reflection.
                    Some(_) => {}
                    None if unspecified => push_local_fallback(&mut candidates, bound, server),
                    None => {}
                }
            } else if unspecified {
                eprintln!(
                    "summrise-mesh: the bind address {bound} is unspecified and no STUN server is \
                 configured; publishing no candidates (the relay is the floor)"
                );
            }
        }
        let endpoint = MeshEndpoint::server_with_socket(identity.clone(), socket)?;
        let brokers = Arc::new(BrokerSet::new(config.brokers.clone()));
        let registration = Rendezvous::new(identity.clone(), candidates.clone(), ttl_ms)
            .with_timeout(Duration::from_millis(config.lookup_timeout_ms.max(1)))
            .with_broker_trust(config.broker_trust.clone());
        let refresh = if publish {
            // At least one broker must take the registration; the others are
            // recorded in the shared health and retried by the refresh.
            register_everywhere(&registration, &brokers).await?;

            // The refresh is a task, not a hook on every call: a session that is
            // idle must stay findable. It re-signs (a fresh `issued_at_ms`), so the
            // broker's ttl is measured from the last refresh, and a failed refresh
            // is retried on the next tick instead of ending the session.
            let refresh_identity = identity.clone();
            let refresh_candidates = candidates.clone();
            let refresh_brokers = Arc::clone(&brokers);
            let period = Duration::from_millis(refresh_ms.max(1));
            let refresh_trust = config.broker_trust.clone();
            Some(tokio::spawn(async move {
                let registration = Rendezvous::new(refresh_identity, refresh_candidates, ttl_ms)
                    .with_timeout(Duration::from_millis(config.lookup_timeout_ms.max(1)))
                    .with_broker_trust(refresh_trust);
                loop {
                    tokio::time::sleep(period).await;
                    let _ = register_everywhere(&registration, &refresh_brokers).await;
                }
            }))
        } else {
            // Client-only: no registration was published, so there is nothing to refresh.
            None
        };

        Ok(Self {
            identity,
            path: Path::new(config.punch_timeout_ms, STABLE_WINDOW_MS),
            endpoint,
            registration,
            brokers,
            relays: config.relays,
            relay_cursor: AtomicUsize::new(0),
            punch_timeout_ms: config.punch_timeout_ms,
            lookup_timeout_ms: config.lookup_timeout_ms,
            candidates,
            path_peer: None,
            refresh,
        })
    }

    /// The state of the path to the peer most recently passed to
    /// [`MeshSession::connect`].
    ///
    /// [`PathState::Idle`] before the first connect.
    pub fn path(&self) -> PathState {
        self.path.state()
    }

    /// The serve half of this session, detached so the session stays free to dial.
    ///
    /// Take it before serving: [`ServeHalf::serve`] borrows only the half, while
    /// [`MeshSession::connect`] needs the session itself.
    pub fn serve_half(&self) -> ServeHalf {
        ServeHalf {
            endpoint: self.endpoint.clone(),
            registration: self.registration.clone(),
            brokers: Arc::clone(&self.brokers),
            relays: self.relays.clone(),
            identity: self.identity.clone(),
        }
    }
}
