//! The mesh session: identity, rendezvous and a path, tied together.
//!
//! A [`MeshSession`] is the object a device holds while it is part of the mesh.
//! [`MeshSession::join`] binds the QUIC endpoint, publishes the address it can be
//! reached at, and keeps that registration fresh. [`MeshSession::connect`] then
//! drives one [`summrise_core::mesh::Path`] from the rendezvous to a
//! [`Channel`] — direct when the pinned QUIC handshake works, through the relay
//! when it does not. [`MeshSession::serve`] is the passive half: an accept loop
//! for a device that is idle, so a peer can open a direct channel without this
//! side calling `connect` at the same instant, and a relay-inbox poll so a peer
//! whose direct path is dead can still meet it on the relay floor.
//!
//! **The decisions are `core`'s.** The punch deadline, the fallback reason, the
//! retry budget, the backoff and the 60 s stable-window reset all come from
//! `Path`; this module feeds it observations and the instant of each one, and
//! carries out the actions. It adds no rule of its own.
//!
//! **Time.** `Path` reads no clock. The caller seeds a connect with `now_ms`,
//! and the session advances that value with the monotonic time it actually
//! spent waiting, only so it can compare against the deadlines `Path` handed
//! back (`StartPunch { deadline_ms }`) and tick them when they are due. Two
//! transport bounds are not path decisions: [`RELAY_PATIENCE`] and
//! [`MeshConfig::lookup_timeout_ms`]. The relay is the floor, so a relay that
//! never answers cannot hold a connect forever; the broker exchange is bounded
//! because a broker that accepts TCP and stalls is not a rendezvous. Reaching
//! the lookup bound is a typed [`RendezvousError::Timeout`], never a fabricated
//! `Path` tick: the path deadline has not passed, and only the path may say
//! that it has.
//!
//! **The registration is kept fresh by a task.** `join` publishes the bound
//! address and then re-signs the registration every
//! [`REGISTRATION_REFRESH_MS`], well inside [`REGISTRATION_TTL_MS`], until the
//! session is dropped. A session that cannot reach the broker keeps trying: a
//! lapsed registration makes the peer unreachable (the broker answers 404), it
//! does not break a path that is already up.
//!
//! **The direct roles are computed, not raced.** As in [`crate::relay_tls`],
//! the **lower** public key is the TLS **server**: it accepts the QUIC
//! connection, issues the fresh challenge, and verifies the dialer's signed
//! hello. The **higher** key is the TLS **client**: it dials each UDP candidate
//! the rendezvous returned, under the deadline `Path` set. Both peers compute
//! the same answer from the same two keys, so there is exactly one connection
//! per pair and no "both dialled" duplicate to reconcile. The relay's TLS roles
//! are the same rule.
//!
//! **The address is a hint.** Candidates are tried in the order the peer
//! published them; a wrong or dead one costs a failed handshake, and the
//! pinned certificate decides whether the dial reached the right machine. The
//! punch deadline is split across the candidates: an equal slice each, never
//! less than [`MIN_CANDIDATE_SLICE_MS`], so one blackholed address cannot
//! consume the time the live candidate after it needs. Only when every slice
//! has been spent does the session report the failure to `Path`. A budget
//! shorter than one second per candidate makes the attempt run past the
//! path's deadline, deliberately: the alternative is abandoning a candidate
//! before a QUIC handshake could plausibly finish.
//!
//! **A stranger cannot hold the accept loop.** [`MeshSession::serve`] takes one
//! connection at a time from the endpoint and authenticates it in its own task,
//! under one deadline that covers the QUIC handshake, the challenge, the hello
//! and its verification. A connection that stalls, or fails verification, is
//! closed and the loop moves on; the real peer's connection is never queued
//! behind it. The authenticated [`Channel`] is handed to the caller's async
//! closure, which runs in that connection's task.
//!
//! **AND ONLY SO MANY STRANGERS.** The loop holds at most
//! [`MAX_SERVED_SESSIONS`] served sessions; the permit is taken BEFORE the
//! handshake and carried by the connection's task, so a dialer that connects
//! and says nothing still costs a counted slot, and one over the cap is closed
//! rather than queued behind it.
//!
//! **The relay inbox is a doorbell, not a mailbox.** A `connect` that falls to
//! the relay first leaves a signed [`ConnectRequest`] at the broker, naming the
//! pair's relay session; a `serve` polls that inbox every
//! [`REQUEST_POLL_INTERVAL`] and meets each request on the relay under its
//! `session_id`, authenticating the peer with the same
//! [`RelayTlsSession::for_peer`] the dialer uses. The request holds three names
//! and two stamps and no payload, and the broker hands it out once. A request
//! that expires before a serving peer collects it is
//! [`SessionError::RequestExpired`] in the dialer, never a wait on the relay's
//! longer pair timeout; a request a served session refuses is dropped without
//! ending either loop.
//!
//! **The candidates are the bound address and, when a reflector answers, the
//! reflected one.** The STUN exchange runs on the very socket quinn will own,
//! before the endpoint is built: a NAT mapping belongs to that socket's
//! 5-tuple, so a reflection asked on a separate socket would name a port QUIC
//! is not listening on. The mapping persists while the socket is open. An
//! unspecified bound address (`0.0.0.0` or `[::]`) is never a candidate: no
//! peer can dial it. With a wildcard bind the reflection is the only
//! candidate; if the reflector is silent, the join asks the kernel for the
//! local address it would use to reach the reflector and publishes that with
//! the socket's own port. Without a reflector, a wildcard bind publishes
//! nothing and says so: the relay is the floor. A reflector that is dead,
//! silent, or speaks something other than STUN is one log line, because a
//! missing reflection costs a direct path, not the session.
//!
//! The 60 s stable-window rule is proven where the clock can be moved:
//! `summrise_core::mesh::tests::a_path_up_for_the_stable_window_starts_the_retries_over`.
//! A session cannot fake time; it takes every instant from its caller.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::Duration;

use summrise_core::mesh::{Path, PathState};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use crate::endpoint::{EndpointError, MeshEndpoint};
use crate::hello::PublicKey;
use crate::keys::Identity;
use crate::relay::RelayClient;
use crate::relay_tls::RelayTlsSession;
use crate::rendezvous::{self, Candidate, CandidateKind, ConnectRequest, Rendezvous};

/// The broker the session registers with.
pub use axum::http::Uri;

/// A peer is named by its Ed25519 public key in lowercase hex — the same name
/// the rendezvous publishes and the signed hello carries.
pub type PeerId = str;

mod config;

pub use config::{
    MeshConfig, SessionError, LOOKUP_TIMEOUT_MS, MAX_SERVED_SESSIONS, MIN_CANDIDATE_SLICE_MS,
    REGISTRATION_REFRESH_MS, REGISTRATION_TTL_MS, RELAY_PATIENCE, REQUEST_POLL_INTERVAL,
    REQUEST_TTL_MS, STABLE_WINDOW_MS, STUN_TIMEOUT,
};

/// A caller-supplied predicate over an authenticated peer id: `true` serves it.
///
/// The session adds no policy of its own: it never reads a workspace, a grant or a revocation
/// list. A device supplies the console's signed revocation snapshot here, so a revoked peer takes
/// no serve slot; the mesh crate stays a transport.
pub type PeerFilter = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// The most punch candidates a unioned lookup hands to the path.
///
/// Every broker may answer with its own list, and the same peer is registered
/// at several of them; the union is deduped and then capped so a hostile or
/// stale registration cannot turn one lookup into thousands of handshakes.
pub const MAX_CANDIDATES: usize = 8;

mod brokers;

use brokers::{register_everywhere, BrokerSet};

mod channel;

use channel::Transport;
pub use channel::{Channel, DialHandle, ServeHalf};

mod connect;
mod direct;
mod relay;

/// A joined mesh session.
///
/// One session owns one path at a time: the peer most recently passed to
/// [`MeshSession::connect`]. Connecting to a different peer starts a fresh
/// path; connecting to the same peer again reports the previous channel as
/// closed, so the retry count and backoff are `Path`'s.
pub struct MeshSession {
    identity: Identity,
    path: Path,
    endpoint: MeshEndpoint,
    /// The client that signs and publishes this session's registration.
    registration: Rendezvous,
    /// The broker set, in preference order, with its shared liveness.
    brokers: Arc<BrokerSet>,
    /// The relay set, in preference order. Empty is a direct-only session.
    relays: Vec<SocketAddr>,
    /// Where the next relay attempt starts: advanced when a pairing fails so a
    /// dead relay is not tried forever.
    relay_cursor: AtomicUsize,
    punch_timeout_ms: u64,
    lookup_timeout_ms: u64,
    /// What the broker currently holds for this session, served locally too.
    candidates: Vec<Candidate>,
    /// The peer `path` describes, if any.
    path_peer: Option<PublicKey>,
    /// Aborted when the session is dropped.
    refresh: JoinHandle<()>,
}

impl fmt::Debug for MeshSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MeshSession")
            .field("identity", &self.identity.public_hex())
            .field("path", &self.path.state())
            .field("brokers", &self.brokers.endpoints)
            .field("relays", &self.relays)
            .field("candidates", &self.candidates)
            .finish_non_exhaustive()
    }
}

impl Drop for MeshSession {
    fn drop(&mut self) {
        self.refresh.abort();
    }
}

/// Take one served-session slot, if any is free.
///
/// One rule for both paths: the direct accept loop and the relay poller admit a served session through
/// here. Without the poller's use, the broker inbox was a way around `max_served`: one handler task per
/// drained request, unbounded by the cap that the direct path enforces.
fn take_session_slot(slots: &Arc<Semaphore>) -> Option<tokio::sync::OwnedSemaphorePermit> {
    slots.clone().try_acquire_owned().ok()
}

/// Log a refused served session at most O(log n) times.
///
/// The accept loop runs at the dialer's rate; one synchronous `eprintln!` per refusal would let a caller
/// fill stderr (and the journal) without limit while the cap is full.
fn refuse_logged(cap: usize) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static REFUSED: AtomicU64 = AtomicU64::new(0);
    let count = REFUSED.fetch_add(1, Ordering::Relaxed) + 1;
    if count == 1 || count.is_power_of_two() {
        eprintln!(
            "[summrise-mesh] serve at its {cap}-session cap; refused {count} connection(s) so far"
        );
    }
}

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
        Self::join_with_ttl(
            identity,
            config,
            REGISTRATION_TTL_MS,
            REGISTRATION_REFRESH_MS,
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
        // An unspecified address is not a candidate: no peer can dial
        // `0.0.0.0` or `[::]`. A specified bind is the first candidate.
        let unspecified = bound.ip().is_unspecified();
        let mut candidates = Vec::new();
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
        let endpoint = MeshEndpoint::server_with_socket(identity.clone(), socket)?;
        let brokers = Arc::new(BrokerSet::new(config.brokers.clone()));
        let registration = Rendezvous::new(identity.clone(), candidates.clone(), ttl_ms)
            .with_timeout(Duration::from_millis(config.lookup_timeout_ms.max(1)))
            .with_broker_trust(config.broker_trust.clone());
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
        let refresh = tokio::spawn(async move {
            let registration = Rendezvous::new(refresh_identity, refresh_candidates, ttl_ms)
                .with_timeout(Duration::from_millis(config.lookup_timeout_ms.max(1)))
                .with_broker_trust(refresh_trust);
            loop {
                tokio::time::sleep(period).await;
                let _ = register_everywhere(&registration, &refresh_brokers).await;
            }
        });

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
    /// connect-request inbox every [`REQUEST_POLL_INTERVAL`]. Each request that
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

/// Aborts a spawned task when dropped.
///
/// A `serve` future can be aborted by its caller, and dropping it must stop the
/// relay poller that it started: the poller holds the handler and would
/// otherwise keep asking the broker for work for the life of the runtime.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The requester key a connect request names, when this session can serve it.
///
/// `None` is a refusal: the request names another target, it names this
/// session's own key, or its signature does not verify. A refused request is
/// dropped; it never ends the poll or the accept loop.
fn servable_requester(
    request: &ConnectRequest,
    my_id: &str,
    my_key: &PublicKey,
) -> Option<PublicKey> {
    if request.target_id != my_id {
        return None;
    }
    let requester = Identity::public_from_hex(&request.requester_id).ok()?;
    if requester == *my_key {
        return None;
    }
    request.verify_self().ok()?;
    Some(requester)
}

/// Meet one connect request at the relay and authenticate the requester.
///
/// The request's `session_id` is the relay's pairing name; the TLS roles and
/// the pinned key come from [`RelayTlsSession::for_peer`], exactly as on the
/// dialing side. Every failure — a relay that does not pair in time, a bad
/// session id, a TLS or hello refusal — is `None`: the request is spent and the
/// serving loop keeps going.
async fn meet_at_relay(
    identity: &Identity,
    relay: SocketAddr,
    requester: PublicKey,
    request: ConnectRequest,
) -> Option<Channel> {
    let ConnectRequest {
        requester_id,
        session_id,
        ..
    } = request;
    let resolver = HashMap::from([(requester_id.clone(), requester)]);
    let stream = tokio::time::timeout(RELAY_PATIENCE, RelayClient::connect(relay, &session_id))
        .await
        .ok()?
        .ok()?
        .into_inner();
    let session = tokio::time::timeout(
        RELAY_PATIENCE,
        RelayTlsSession::for_peer(identity, &requester, stream, &resolver),
    )
    .await
    .ok()?
    .ok()?;
    Some(Channel {
        peer: requester,
        peer_id: requester_id,
        transport: Transport::Relayed(session),
    })
}

/// Split a relay session id into its base and the relay it names.
///
/// A suffix that is not a socket address is treated as no suffix: the legacy id
/// was hex only, so this can only come from a malformed or foreign writer, and
/// the primary is then the safe meeting point.
fn split_relay_session(session_id: &str) -> (&str, Option<SocketAddr>) {
    match session_id.rsplit_once('@') {
        Some((base, suffix)) => match suffix.parse() {
            Ok(relay) => (base, Some(relay)),
            Err(_) => (session_id, None),
        },
        None => (session_id, None),
    }
}

/// The relay a target may meet one request on.
///
/// `None` is a refusal: the request names a relay this target does not
/// configure, so dialing it would be a hop outside the operator's set. No
/// suffix is the primary, the legacy meeting point.
fn target_relay(relays: &[SocketAddr], session_id: &str) -> Option<SocketAddr> {
    match split_relay_session(session_id).1 {
        Some(relay) if relays.contains(&relay) => Some(relay),
        Some(_) => None,
        None => relays.first().copied(),
    }
}

/// Append the local address the kernel would use to reach `server`, carrying
/// the QUIC socket's own port.
///
/// This is the fallback for a wildcard bind whose reflector did not answer:
/// the bound address is `0.0.0.0` and cannot be dialled, but the route to the
/// reflector still names the interface a peer on the same network can use. A
/// failure to discover one is one line, and the relay remains the floor.
fn push_local_fallback(candidates: &mut Vec<Candidate>, bound: SocketAddr, server: SocketAddr) {
    match local_candidate(bound, server) {
        Some(local) => candidates.push(Candidate::new(
            CandidateKind::Udp,
            local.to_string(),
            rendezvous::now_ms(),
        )),
        None => eprintln!(
            "summrise-mesh: could not discover a local address towards the STUN server {server}; \
             publishing no candidates (the relay is the floor)"
        ),
    }
}

/// The local address a route to `server` would use, with `bound`'s port.
///
/// The QUIC socket itself is not connected: connecting it would make quinn's
/// destination-addressed sends fail on some platforms. A throwaway UDP socket
/// on the same address family performs the route lookup; its source IP is
/// combined with the bound port of the socket quinn will own.
fn local_candidate(bound: SocketAddr, server: SocketAddr) -> Option<SocketAddr> {
    // A route lookup across families says nothing about the socket's family.
    if bound.is_ipv4() != server.is_ipv4() {
        return None;
    }
    let wildcard: SocketAddr = if server.is_ipv4() {
        "0.0.0.0:0".parse().expect("a static wildcard address")
    } else {
        "[::]:0".parse().expect("a static wildcard address")
    };
    let probe = std::net::UdpSocket::bind(wildcard).ok()?;
    probe.connect(server).ok()?;
    let local = probe.local_addr().ok()?;
    if local.ip().is_unspecified() {
        return None;
    }
    Some(SocketAddr::new(local.ip(), bound.port()))
}

#[cfg(test)]
mod tests;
