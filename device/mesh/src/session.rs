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

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use summrise_core::mesh::{Path, PathAction, PathEvent, PathState};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};

use crate::endpoint::{EndpointError, MeshEndpoint, PeerSession};
use crate::frame::{self, Frame, FrameError};
use crate::hello::{PinResolver, PublicKey};
use crate::keys::{self, Identity};
use crate::relay::{RelayClient, RelayError};
use crate::relay_tls::{RelayTlsError, RelayTlsSession};
use crate::rendezvous::{
    self, BrokerEndpoint, BrokerTrust, Candidate, CandidateKind, ConnectRequest, Rendezvous,
    RendezvousError,
};

/// The broker the session registers with.
pub use axum::http::Uri;

/// A peer is named by its Ed25519 public key in lowercase hex — the same name
/// the rendezvous publishes and the signed hello carries.
pub type PeerId = str;

/// How long a usable path must stay up before a close resets the retry count.
///
/// This is `Path`'s stable-window rule (the design's "a path that worked for a
/// minute is retry 1, not retry 7"), handed to it at construction rather than
/// re-derived here.
pub const STABLE_WINDOW_MS: u64 = 60_000;

/// How long a published registration is fresh, by default.
pub const REGISTRATION_TTL_MS: u64 = 30_000;

/// How often the refresh task re-signs the registration, by default.
pub const REGISTRATION_REFRESH_MS: u64 = 10_000;

/// The most served sessions one accept loop holds at once, by default.
///
/// Each served session is a QUIC connection, a task and the frames it carries. A device serves a
/// handful of peers, so 64 is generous; the cap keeps a reachable device from being turned into a
/// connection sink by dialers that complete a handshake and then say nothing. A connection over the
/// cap is refused before the handshake, which the caller sees as a failed connect.
pub const MAX_SERVED_SESSIONS: usize = 64;

/// How long one relay pairing or relay TLS handshake may take.
///
/// The relay is the floor, so there is no fallback to order when it does not
/// answer. This is a transport patience, not a path decision: `Path` has
/// already decided [`PathState::Relayed`] before the relay is dialled.
pub const RELAY_PATIENCE: Duration = Duration::from_secs(10);

/// How often a serving session polls the broker for its connect requests.
///
/// The poll is what lets an idle session meet a relay fallback without ever
/// calling `connect`. A dialer's request must stay fresh for at least one poll
/// plus the TLS handshake after it, which is why [`REQUEST_TTL_MS`] is a
/// multiple of this interval.
pub const REQUEST_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// How long a relay connect request stays in the broker's inbox, by default.
///
/// It is the dialer's patience for the serving peer to collect the request and
/// join the relay. Ten seconds covers several [`REQUEST_POLL_INTERVAL`] polls
/// and the TLS handshake, and is the same order as [`RELAY_PATIENCE`]: a
/// request that outlived the relay wait would be a hang dressed as a retry.
pub const REQUEST_TTL_MS: u64 = 10_000;

/// How long one broker exchange may take, in milliseconds, by default.
///
/// It is the same order as [`RELAY_PATIENCE`] and short enough that a broker
/// that accepted TCP but never answers cannot spend a whole punch timeout.
/// A session takes its value from [`MeshConfig::lookup_timeout_ms`].
pub const LOOKUP_TIMEOUT_MS: u64 = 10_000;

/// How long the join waits for the STUN reflector before publishing the bound
/// address only.
///
/// A reflector that has not answered in two seconds is not going to make the
/// join useful; the relay floor is still there. This is a startup patience,
/// not a path decision.
pub const STUN_TIMEOUT: Duration = Duration::from_secs(2);

/// The time every punch candidate is given, at least.
///
/// A punch deadline is split equally across the candidates still to try. The
/// floor keeps a short budget from writing off a blackholed address in a few
/// milliseconds: every candidate gets enough time for a QUIC handshake, and
/// the failure reaches `Path` only after all of them have had their slice.
pub const MIN_CANDIDATE_SLICE_MS: u64 = 1_000;

/// What a session needs to join a mesh.
#[derive(Clone, Debug)]
pub struct MeshConfig {
    /// The rendezvous brokers, in preference order. Never empty: a mesh with
    /// no broker has nowhere to publish its address or find a peer, so
    /// [`MeshConfig::validate`] refuses it at startup.
    pub brokers: Vec<BrokerEndpoint>,
    /// The relay floors, in preference order. Empty means "direct only": a
    /// connect that needs the relay fails with
    /// [`SessionError::RelayUnavailable`] instead of hanging.
    pub relays: Vec<SocketAddr>,
    /// The local UDP address the QUIC endpoint binds. Port `0` asks the OS for
    /// one; a specified bound address is one of the candidates the session
    /// publishes.
    pub bind: SocketAddr,
    /// The STUN reflector to ask, on the same socket QUIC will own, what this
    /// session's public address looks like from there.
    ///
    /// `None` publishes the bound address only when it is specified; a
    /// wildcard bind with no reflector publishes nothing, because `0.0.0.0`
    /// is not an address a peer can dial and the relay is the floor. A
    /// reflector that is silent, dead, or speaks something other than STUN is
    /// one log line: the join continues with the best local address it has,
    /// because a missing reflection costs a direct path, not the session.
    pub stun_server: Option<SocketAddr>,
    /// The one timeout `Path` uses for both the rendezvous wait and the punch.
    pub punch_timeout_ms: u64,
    /// How long one broker exchange may take, in milliseconds.
    ///
    /// This bounds the rendezvous client's HTTP exchange, including the
    /// connect, the write and the whole answer. A lookup is additionally
    /// bounded by the rendezvous deadline `Path` armed; this value is the
    /// transport patience, not a second path clock. Reaching it is a typed
    /// [`RendezvousError::Timeout`], never a `Path` tick: the path deadline
    /// has not been reached, so the session must not claim it has.
    pub lookup_timeout_ms: u64,
    /// What this session trusts about the broker: its pinned keys and whether
    /// public plaintext was explicitly allowed. The default trusts no pin, which
    /// is exactly the plaintext loopback broker; an `https` broker needs one.
    pub broker_trust: BrokerTrust,
}

/// A caller-supplied predicate over an authenticated peer id: `true` serves it.
///
/// The session adds no policy of its own: it never reads a workspace, a grant or a revocation
/// list. A device supplies the console's signed revocation snapshot here, so a revoked peer takes
/// no serve slot; the mesh crate stays a transport.
pub type PeerFilter = Arc<dyn Fn(&str) -> bool + Send + Sync>;

impl MeshConfig {
    /// The broker the single-endpoint paths speak to: the first configured.
    pub fn primary_broker(&self) -> &BrokerEndpoint {
        self.brokers
            .first()
            .expect("a MeshConfig has a broker; validate() refuses an empty set")
    }

    /// The relay the single-relay paths meet at, when one is configured.
    pub fn primary_relay(&self) -> Option<SocketAddr> {
        self.relays.first().copied()
    }

    /// Refuse a set the session cannot use: no broker, too many, or a
    /// duplicate origin.
    ///
    /// A legacy config is a one-element set and passes exactly as it did
    /// before the set existed.
    pub fn validate(&self) -> Result<(), RendezvousError> {
        if self.brokers.is_empty() {
            return Err(RendezvousError::BadUrl(
                "a mesh needs at least one broker".to_owned(),
            ));
        }
        if self.brokers.len() > rendezvous::MAX_BROKERS {
            return Err(RendezvousError::BadUrl(format!(
                "a mesh configures at most {} brokers, not {}",
                rendezvous::MAX_BROKERS,
                self.brokers.len()
            )));
        }
        if self.relays.len() > rendezvous::MAX_RELAYS {
            return Err(RendezvousError::BadUrl(format!(
                "a mesh configures at most {} relays, not {}",
                rendezvous::MAX_RELAYS,
                self.relays.len()
            )));
        }
        let mut origins = std::collections::HashSet::new();
        for broker in &self.brokers {
            if !origins.insert(broker.authority().to_ascii_lowercase()) {
                return Err(RendezvousError::BadUrl(format!(
                    "the broker {} is listed twice; one origin is one endpoint",
                    broker.authority()
                )));
            }
        }
        Ok(())
    }
}

/// Why a session could not be joined or a peer could not be reached.
#[derive(Debug)]
pub enum SessionError {
    /// The peer id is not an Ed25519 public key in hex.
    BadPeerId(String),
    /// The peer id names this session's own key.
    SamePeer,
    /// The broker has no fresh registration for the peer — the lookup was a
    /// 404. Nothing is dialled and no path is spent.
    UnknownPeer(String),
    /// The broker exchange failed for a reason other than "unknown peer".
    Rendezvous(RendezvousError),
    /// The local QUIC endpoint could not be built or bound.
    Endpoint(EndpointError),
    /// The path chose the relay, but this session was not configured with one.
    RelayUnavailable,
    /// The relay did not pair this session with the peer in time.
    RelayTimeout,
    /// The connect request left at the broker expired before a serving peer
    /// collected it and met this session on the relay.
    ///
    /// This is the typed outcome of a relay fallback nobody answered: the
    /// dialer waits no longer than the request it published, rather than the
    /// relay's longer pair timeout.
    RequestExpired,
    /// Pairing through the relay failed.
    Relay(RelayError),
    /// The TLS session inside the relay splice failed.
    RelayTls(RelayTlsError),
    /// The path has no attempts left (six consecutive closes).
    Exhausted,
    /// A frame could not be read or written on the channel.
    Frame(FrameError),
    /// `Path` produced no action when the driver expected one. This is a
    /// defect in the session, not a condition a peer can cause.
    Stalled(PathState),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadPeerId(peer) => {
                write!(f, "{peer:?} is not a mesh peer id (a hex Ed25519 key)")
            }
            Self::SamePeer => f.write_str("a session cannot connect to its own key"),
            Self::UnknownPeer(peer) => {
                write!(f, "the rendezvous has no fresh registration for {peer}")
            }
            Self::Rendezvous(error) => write!(f, "{error}"),
            Self::Endpoint(error) => write!(f, "{error}"),
            Self::RelayUnavailable => {
                f.write_str("the path needs the relay, but the session has none configured")
            }
            Self::RelayTimeout => f.write_str("the relay did not answer in time"),
            Self::RequestExpired => {
                f.write_str("the relay connect request expired before the peer met it")
            }
            Self::Relay(error) => write!(f, "the relay pairing failed: {error}"),
            Self::RelayTls(error) => write!(f, "{error}"),
            Self::Exhausted => f.write_str("the mesh path exhausted its retry budget"),
            Self::Frame(error) => write!(f, "{error}"),
            Self::Stalled(state) => {
                write!(
                    f,
                    "the mesh path stalled in {state:?} with no action to take"
                )
            }
        }
    }
}

impl std::error::Error for SessionError {}

impl From<RendezvousError> for SessionError {
    fn from(error: RendezvousError) -> Self {
        Self::Rendezvous(error)
    }
}

impl From<EndpointError> for SessionError {
    fn from(error: EndpointError) -> Self {
        Self::Endpoint(error)
    }
}

impl From<RelayError> for SessionError {
    fn from(error: RelayError) -> Self {
        Self::Relay(error)
    }
}

impl From<RelayTlsError> for SessionError {
    fn from(error: RelayTlsError) -> Self {
        Self::RelayTls(error)
    }
}

impl From<FrameError> for SessionError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

/// The most punch candidates a unioned lookup hands to the path.
///
/// Every broker may answer with its own list, and the same peer is registered
/// at several of them; the union is deduped and then capped so a hostile or
/// stale registration cannot turn one lookup into thousands of handshakes.
pub const MAX_CANDIDATES: usize = 8;

/// The first wait after one broker failure, and the cap. Consecutive failures
/// double the wait: 1 s, 2 s, 4 s, 8 s, 16 s, then 30 s.
const HEALTH_BACKOFF_BASE_MS: u64 = 1_000;
const HEALTH_BACKOFF_MAX_MS: u64 = 30_000;

/// How many seen connect notes the relay poll remembers, and for how long.
///
/// A note is carried by every broker the dialer could reach, so the same
/// `(requester, session)` arrives more than once. Two request ttls is past the
/// point where any copy can still be fresh.
const NOTE_DEDUPE_CAP: usize = 256;
const NOTE_DEDUPE_TTL_MS: u64 = REQUEST_TTL_MS * 2;

/// One broker's liveness as this session sees it.
///
/// It is a reachability fact, never presence: a broker that answers says
/// nothing about which devices are online. It lives in memory only.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct EndpointHealth {
    consecutive_failures: u32,
    retry_at_ms: u64,
}

impl EndpointHealth {
    fn is_available(&self, now_ms: u64) -> bool {
        self.consecutive_failures == 0 || now_ms >= self.retry_at_ms
    }

    fn record_success(&mut self) {
        *self = Self::default();
    }

    fn record_failure(&mut self, now_ms: u64) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.retry_at_ms = now_ms.saturating_add(health_backoff_ms(self.consecutive_failures));
    }
}

/// The wait after `failures` consecutive failures: 1 s doubling to 30 s.
fn health_backoff_ms(failures: u32) -> u64 {
    let doublings = failures.saturating_sub(1).min(5);
    (HEALTH_BACKOFF_BASE_MS << doublings).min(HEALTH_BACKOFF_MAX_MS)
}

/// Whether a failure count is worth a log line: the first, then each doubling.
///
/// A broker that stays down is retried every refresh; printing every failure
/// would let an outage fill stderr without bound.
fn should_log_failure(failures: u32) -> bool {
    failures.is_power_of_two()
}

/// The configured brokers and the liveness this session keeps for them.
///
/// Shared by the session, the refresh task and the relay poller. Health is one
/// in-memory fact per endpoint; it never removes an endpoint, and it is never
/// persisted.
#[derive(Clone)]
struct BrokerSet {
    endpoints: Vec<BrokerEndpoint>,
    health: Vec<Arc<Mutex<EndpointHealth>>>,
}

impl BrokerSet {
    fn new(endpoints: Vec<BrokerEndpoint>) -> Self {
        let health = endpoints
            .iter()
            .map(|_| Arc::new(Mutex::new(EndpointHealth::default())))
            .collect();
        Self { endpoints, health }
    }

    fn origin(&self, index: usize) -> String {
        self.endpoints[index].origin.to_string()
    }

    /// The endpoints to try, in order: the healthy ones first, in configured
    /// order. An endpoint whose backoff has not expired is skipped while a
    /// healthy one exists; when every endpoint is backed off they are all
    /// tried again, because an outage is not a reason to stop trying.
    fn attempt_order(&self, now_ms: u64) -> Vec<usize> {
        let mut available = Vec::with_capacity(self.endpoints.len());
        let mut backed_off = Vec::new();
        for (index, health) in self.health.iter().enumerate() {
            let health = health.lock().expect("the health lock is held briefly");
            if health.is_available(now_ms) {
                available.push(index);
            } else {
                backed_off.push(index);
            }
        }
        if available.is_empty() {
            backed_off
        } else {
            available
        }
    }

    fn record_success(&self, index: usize) {
        self.health[index]
            .lock()
            .expect("the health lock is held briefly")
            .record_success();
    }

    fn record_failure(&self, index: usize, now_ms: u64) {
        let failures = {
            let mut health = self.health[index]
                .lock()
                .expect("the health lock is held briefly");
            health.record_failure(now_ms);
            health.consecutive_failures
        };
        if should_log_failure(failures) {
            eprintln!(
                "[summrise-mesh] broker {} failed {failures} time(s) in a row; \
                 waiting {} ms before trying it again",
                self.endpoints[index].origin,
                health_backoff_ms(failures)
            );
        }
    }
}

/// Publish the registration at every broker, concurrently.
///
/// Success is at least one broker; a failed endpoint is recorded in the shared
/// health and retried by the next refresh. When none succeeded the last typed
/// error is returned, so a caller can tell a refusal from a dead network.
async fn register_everywhere(
    registration: &Rendezvous,
    brokers: &BrokerSet,
) -> Result<usize, RendezvousError> {
    let mut tasks = JoinSet::new();
    for index in brokers.attempt_order(rendezvous::now_ms()) {
        let registration = registration.clone();
        let broker = brokers.origin(index);
        tasks.spawn(async move { (index, registration.register(&broker).await) });
    }
    let mut succeeded = 0;
    let mut last_error = None;
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok((index, Ok(()))) => {
                brokers.record_success(index);
                succeeded += 1;
            }
            Ok((index, Err(error))) => {
                brokers.record_failure(index, rendezvous::now_ms());
                last_error = Some(error);
            }
            Err(_) => {
                last_error = Some(RendezvousError::Malformed(
                    "a broker registration task failed".to_owned(),
                ));
            }
        }
    }
    if succeeded > 0 {
        Ok(succeeded)
    } else {
        Err(last_error
            .unwrap_or_else(|| RendezvousError::Malformed("no broker was tried".to_owned())))
    }
}

/// Drain every broker's connect inbox once and merge the answers.
///
/// Each broker's inbox is one-shot, so this is the whole tick: whatever comes
/// back is removed from the broker. A broker that fails is recorded in the
/// shared health and contributes nothing; the next tick retries it.
async fn poll_requests(
    registration: &Rendezvous,
    brokers: &BrokerSet,
    peer_id: &str,
) -> Vec<ConnectRequest> {
    let mut tasks = JoinSet::new();
    for index in brokers.attempt_order(rendezvous::now_ms()) {
        let registration = registration.clone();
        let broker = brokers.origin(index);
        let peer_id = peer_id.to_owned();
        tasks.spawn(async move { (index, registration.requests(&broker, &peer_id).await) });
    }
    let mut merged = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok((index, Ok(requests))) => {
                brokers.record_success(index);
                merged.extend(requests);
            }
            Ok((index, Err(_))) => brokers.record_failure(index, rendezvous::now_ms()),
            Err(_) => {}
        }
    }
    merged
}

/// The bounded memory of connect notes the relay poller has already met.
///
/// The key is `(requester, session)`: that is the pair a duplicate broker note
/// repeats, and the pairing it would cause twice. Oldest entries are evicted
/// first, both by age ([`NOTE_DEDUPE_TTL_MS`]) and by count
/// ([`NOTE_DEDUPE_CAP`]).
struct NoteDedupe {
    seen: VecDeque<(String, String, u64)>,
    keys: HashSet<(String, String)>,
}

impl NoteDedupe {
    fn new() -> Self {
        Self {
            seen: VecDeque::new(),
            keys: HashSet::new(),
        }
    }

    /// Remember `request` and say whether this is the first copy.
    fn admit(&mut self, request: &ConnectRequest, now_ms: u64) -> bool {
        self.expire(now_ms);
        let key = (request.requester_id.clone(), request.session_id.clone());
        if !self.keys.insert(key.clone()) {
            return false;
        }
        self.seen.push_back((key.0, key.1, now_ms));
        while self.seen.len() > NOTE_DEDUPE_CAP {
            if let Some((requester, session, _)) = self.seen.pop_front() {
                self.keys.remove(&(requester, session));
            }
        }
        true
    }

    fn expire(&mut self, now_ms: u64) {
        while let Some((_, _, seen_at)) = self.seen.front() {
            if now_ms.saturating_sub(*seen_at) < NOTE_DEDUPE_TTL_MS {
                break;
            }
            if let Some((requester, session, _)) = self.seen.pop_front() {
                self.keys.remove(&(requester, session));
            }
        }
    }
}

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

    /// Reach `peer` and return a channel over the path `Path` chose.
    ///
    /// `now_ms` is the caller's instant, the same clock `Path` takes. The
    /// session returns:
    ///
    /// - [`SessionError::UnknownPeer`] when the broker's lookup is a 404
    ///   (never a hang), before any path is spent;
    /// - [`SessionError::RelayUnavailable`] when direct failed and no relay is
    ///   configured;
    /// - [`SessionError::RequestExpired`] when the relay was needed but no
    ///   serving peer collected the connect request within its ttl;
    /// - [`SessionError::Exhausted`] when `Path` has no attempts left.
    ///
    /// A second connect to the same peer reports the channel it supersedes as
    /// closed, so `Path` counts the retry and waits its backoff. Because
    /// `now_ms` is the caller's clock, a caller that comes back 61 s later
    /// makes that close look stable and the retry count starts over — the same
    /// rule `core` proves with a fake clock.
    ///
    /// A connect future that is dropped while its punch is still running does
    /// not wedge the peer: the next connect to the same peer supersedes the
    /// abandoned attempt by rebuilding its path, and charges no retry for a
    /// call the caller withdrew. A relay fallback that never opened is counted
    /// as a [`PathEvent::RelayClosed`] before the error is returned, so a dead
    /// relay consumes the retry budget instead of looking like a path that was
    /// up for a minute.
    pub async fn connect(&mut self, peer: &PeerId, now_ms: u64) -> Result<Channel, SessionError> {
        let peer_key = Identity::public_from_hex(peer)
            .map_err(|_| SessionError::BadPeerId(peer.to_owned()))?;
        if peer_key == self.identity.public_bytes() {
            return Err(SessionError::SamePeer);
        }
        let peer_id = keys::hex_encode(&peer_key);
        let clock = Clock::new(now_ms);

        // A path belongs to one peer. A different peer starts from Idle; the
        // same peer resumes its path, and the channel this call supersedes is
        // reported closed so `Path` owns the retry count and the backoff.
        let same_peer = self.path_peer == Some(peer_key);
        if !same_peer {
            self.path = Path::new(self.punch_timeout_ms, STABLE_WINDOW_MS);
            self.path_peer = Some(peer_key);
        }
        if self.path.state() == PathState::Closed {
            return Err(SessionError::Exhausted);
        }

        // The instant `Path` armed its rendezvous deadline, turned into the
        // deadline itself. `Path` exposes no deadline accessor, but its
        // `begin_rendezvous` is exactly `at + punch_timeout_ms`; recording the
        // `at` passed to `Start` lets the lookup use the path's own deadline
        // instead of re-deriving one from a later clock read.
        let mut rendezvous_deadline_ms: Option<u64> = None;
        let mut actions: VecDeque<PathAction> = VecDeque::new();
        if same_peer {
            // The entry handling is total over the states a previous connect
            // can leave behind. A `Direct` or `Relayed` path is reported
            // closed, so `Path` counts the retry and owns the backoff. A
            // `Punching` path is a *cancelled* attempt: the previous connect
            // future was dropped while its punch was still running, so it
            // never reached a decision. Rebuilding the path is how the next
            // connect supersedes it — `PunchFailed` would also leave Punching,
            // but it would order a relay the caller never asked for and spend
            // one of six retries on a call that was withdrawn. The abandoned
            // attempt's deadline is discarded with it; a fresh rendezvous
            // timer starts below.
            match self.path.state() {
                PathState::Direct => {
                    let produced = self.path.apply(PathEvent::DirectClosed, clock.now());
                    actions.extend(produced);
                }
                PathState::Relayed => {
                    let produced = self.path.apply(PathEvent::RelayClosed, clock.now());
                    actions.extend(produced);
                }
                PathState::Punching => {
                    self.path = Path::new(self.punch_timeout_ms, STABLE_WINDOW_MS);
                }
                // Idle, Rendezvous (a retry waiting for Start) and Closed (a
                // GiveUp with no actions left) are already in the state the
                // logic below handles.
                PathState::Idle | PathState::Rendezvous | PathState::Closed => {}
            }
        }
        // No close means the first connect (Idle), a retry after a failed
        // lookup (Rendezvous), or a superseded punch (rebuilt above); Start
        // arms the rendezvous. A close that answered Retry waits the backoff
        // before that Start.
        if actions.is_empty() {
            let started_at = clock.now();
            let produced = self.path.apply(PathEvent::Start, started_at);
            if produced.contains(&PathAction::RequestRendezvous) {
                rendezvous_deadline_ms = Some(started_at.saturating_add(self.punch_timeout_ms));
            }
            actions.extend(produced);
        }

        let mut candidates: Vec<SocketAddr> = Vec::new();
        let mut direct: Option<PeerSession> = None;

        while let Some(action) = actions.pop_front() {
            match action {
                PathAction::RequestRendezvous => {
                    let now = clock.now();
                    // The deadline `Path` armed when its `Start` produced this
                    // action. A lookup is bounded by it; it never outlives the
                    // fallback it would trigger.
                    let deadline_ms = rendezvous_deadline_ms
                        .take()
                        .unwrap_or_else(|| now.saturating_add(self.punch_timeout_ms));
                    match self.lookup(&peer_id, deadline_ms, now).await? {
                        Lookup::Candidates(found) => {
                            candidates = found;
                            let produced = self
                                .path
                                .apply(PathEvent::Candidates { fresh: true }, clock.now());
                            actions.extend(produced);
                        }
                        Lookup::TimedOut => {
                            // The lookup ran out the path's own deadline, so
                            // this tick names an instant that really happened.
                            let ticked_at = clock.now();
                            let produced = self
                                .path
                                .apply(PathEvent::Tick { now_ms: ticked_at }, ticked_at);
                            actions.extend(produced);
                        }
                    }
                }
                PathAction::StartPunch { deadline_ms } => {
                    let now = clock.now();
                    if candidates.is_empty() {
                        let produced = self.path.apply(PathEvent::PunchFailed, now);
                        actions.extend(produced);
                        continue;
                    }
                    match self
                        .try_direct(&peer_key, &peer_id, &candidates, deadline_ms, &clock)
                        .await
                    {
                        DirectAttempt::Open(session) => {
                            direct = Some(*session);
                            let produced = self.path.apply(PathEvent::PunchOpen, clock.now());
                            actions.extend(produced);
                        }
                        DirectAttempt::Failed => {
                            let produced = self.path.apply(PathEvent::PunchFailed, clock.now());
                            actions.extend(produced);
                        }
                        DirectAttempt::TimedOut => {
                            let produced = self.path.apply(
                                PathEvent::Tick {
                                    now_ms: deadline_ms,
                                },
                                deadline_ms,
                            );
                            actions.extend(produced);
                        }
                    }
                }
                PathAction::UseDirect => {
                    let session = direct
                        .take()
                        .ok_or(SessionError::Stalled(self.path.state()))?;
                    return Ok(Channel {
                        peer: peer_key,
                        peer_id,
                        transport: Transport::Direct(session),
                    });
                }
                PathAction::UseRelay { .. } => {
                    let result = self.relay_channel(&peer_key, &peer_id).await;
                    match result {
                        Ok(channel) => {
                            // THE CHANNEL IS UP NOW, and this is what arms the stable-window rule:
                            // `Path` ordered the relay earlier, but an order is not an open. The
                            // produced actions are empty by construction (RelayOpen only records the
                            // instant).
                            let _ = self.path.apply(PathEvent::RelayOpen, clock.now());
                            return Ok(channel);
                        }
                        Err(error) => {
                            // The relay never opened: no path carried a frame. Count it as a close;
                            // `connected_at_ms` is None, so this can never look stable and reset the
                            // retry budget. The produced Retry (or GiveUp) is dropped: this connect is
                            // already returning the concrete relay error, and the next connect reads
                            // the state this left.
                            let _ = self.path.apply(PathEvent::RelayClosed, clock.now());
                            return Err(error);
                        }
                    }
                }
                PathAction::Retry { after_ms, .. } => {
                    // The wait belongs to the caller in `Path`'s contract; here
                    // the caller is this session, and it then sends Start at
                    // the instant it actually resumes.
                    tokio::time::sleep(Duration::from_millis(after_ms)).await;
                    let started_at = clock.now();
                    let produced = self.path.apply(PathEvent::Start, started_at);
                    if produced.contains(&PathAction::RequestRendezvous) {
                        rendezvous_deadline_ms =
                            Some(started_at.saturating_add(self.punch_timeout_ms));
                    }
                    actions.extend(produced);
                }
                PathAction::GiveUp { .. } => return Err(SessionError::Exhausted),
            }
        }

        Err(SessionError::Stalled(self.path.state()))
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

/// The serve half of a session, detached from it.
///
/// [`MeshSession::serve`] borrows the whole session for as long as it runs, and
/// [`MeshSession::connect`] needs the session mutably. A device that must accept peers and dial
/// a target from one identity therefore cannot do both with one session - and a second session
/// with the same key is not a workaround: broker registration and the one-shot request inbox
/// are per peer id, so the two sessions would steal each other's connect notes. This half owns
/// what serving needs, so the session itself stays free for `connect`.
#[derive(Clone)]
pub struct ServeHalf {
    endpoint: MeshEndpoint,
    registration: Rendezvous,
    brokers: Arc<BrokerSet>,
    relays: Vec<SocketAddr>,
    identity: Identity,
}

impl ServeHalf {
    /// The relay the single-relay paths meet at, when one is configured.
    fn relay_addr(&self) -> Option<SocketAddr> {
        self.relays.first().copied()
    }

    /// Serve incoming connections until the endpoint closes.
    pub async fn serve<H, Fut>(
        &self,
        handshake_timeout: Duration,
        handler: H,
    ) -> Result<(), SessionError>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.serve_with_cap(handshake_timeout, handler, MAX_SERVED_SESSIONS)
            .await
    }

    /// The same accept loop with an explicit concurrent-session cap.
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

    /// [`serve_with_cap`](Self::serve_with_cap) with the peer filter of [`MeshSession::serve_with_filter`].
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
        let handler = Arc::new(handler);
        // ONE PERMIT PER SERVED SESSION. The permit is taken BEFORE the handshake (a dialer that has
        // completed a handshake but says nothing still costs a connection and a task) and is carried
        // into the connection's task, so it is released exactly when that task ends.
        let slots = Arc::new(Semaphore::new(max_served));
        // The relay inbox is drained in its own task: a broker poll must not
        // hold the direct accept loop. The guard aborts the poller when this
        // future ends or is dropped, so an aborted `serve` does not leave a
        // task polling the broker forever.
        let _relay_poller =
            self.spawn_relay_poller(Arc::clone(&handler), Arc::clone(&slots), filter);
        loop {
            let incoming = match self.endpoint.accept_incoming().await {
                Ok(incoming) => incoming,
                // The endpoint is closed: dropped, or closed by its owner.
                Err(EndpointError::Closed) => return Ok(()),
                Err(error) => return Err(SessionError::Endpoint(error)),
            };
            let Some(permit) = take_session_slot(&slots) else {
                // Dropping the un-accepted `Incoming` refuses the connection without a handshake; the
                // dialer sees a failed connect, not a session that waits for a slot.
                drop(incoming);
                refuse_logged(max_served);
                continue;
            };
            let endpoint = self.endpoint.clone();
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let session = match endpoint
                    .accept_authenticated_within(incoming, &PeerKeyResolver, handshake_timeout)
                    .await
                {
                    Ok(session) => session,
                    // A stalled connection, an unknown key and a bad hello
                    // are all closed by the endpoint. One refusal is not the
                    // end of the accept loop.
                    Err(_) => return,
                };
                let peer = session.peer();
                let peer_id = keys::hex_encode(&peer);
                let channel = Channel {
                    peer,
                    peer_id: peer_id.clone(),
                    transport: Transport::Direct(session),
                };
                handler(peer_id, channel).await;
                drop(permit);
            });
        }
    }

    /// Start the relay inbox poller for [`ServeHalf::serve`].
    ///
    /// The task owns a copy of the rendezvous client, the identity and the
    /// handler, so it does not borrow the session. `None` when the session has
    /// no relay: a request would have nowhere to meet. The returned guard
    /// aborts the task when it is dropped.
    fn spawn_relay_poller<H, Fut>(
        &self,
        handler: Arc<H>,
        slots: Arc<Semaphore>,
        filter: PeerFilter,
    ) -> Option<AbortOnDrop>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        // A relay gates the poller; the exact relay for each request comes from
        // its signed session id, because a target refuses one it does not
        // configure.
        self.relay_addr()?;
        let relays = self.relays.clone();
        let registration = self.registration.clone();
        let brokers = Arc::clone(&self.brokers);
        let identity = self.identity.clone();
        let my_id = identity.public_hex();
        let my_key = identity.public_bytes();
        let task = tokio::spawn(async move {
            let mut ticks = tokio::time::interval(REQUEST_POLL_INTERVAL);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut dedupe = NoteDedupe::new();
            loop {
                ticks.tick().await;
                // A broker that is unreachable, or that has forgotten this
                // session, is retried on the next tick: an idle device must
                // keep accepting direct connections even when the inbox
                // cannot be read.
                for request in poll_requests(&registration, &brokers, &my_id).await {
                    // The same note waits at every broker the dialer reached;
                    // meeting it twice would open two relays for one pair.
                    if !dedupe.admit(&request, rendezvous::now_ms()) {
                        continue;
                    }
                    let Some(requester) = servable_requester(&request, &my_id, &my_key) else {
                        // A request for another target, one that no longer
                        // verifies, or our own key: refuse it, keep polling.
                        continue;
                    };
                    // The caller's predicate, before the note costs a serve slot: a revoked
                    // requester is dropped like any other refused note.
                    if !filter(&request.requester_id) {
                        continue;
                    }
                    let Some(relay) = target_relay(&relays, &request.session_id) else {
                        if let (_, Some(named)) = split_relay_session(&request.session_id) {
                            eprintln!(
                                "[summrise-mesh] dropping a relay request naming {named}: not in this session's relay set"
                            );
                        }
                        continue;
                    };
                    // THE INBOX IS NOT A WAY AROUND THE CAP: a relayed session takes the same permit
                    // as a direct one. With no slot the request is dropped; it is one-shot at the
                    // broker, and the dialer's relay patience produces its own typed timeout.
                    let Some(permit) = take_session_slot(&slots) else {
                        continue;
                    };
                    let handler = Arc::clone(&handler);
                    let identity = identity.clone();
                    tokio::spawn(async move {
                        if let Some(channel) =
                            meet_at_relay(&identity, relay, requester, request).await
                        {
                            let peer_id = channel.peer_id().to_owned();
                            handler(peer_id, channel).await;
                        }
                        drop(permit);
                    });
                }
            }
        });
        Some(AbortOnDrop(task))
    }
}

/// A cloneable handle that dials over a session whose serve half runs elsewhere.
///
/// [`MeshSession::connect`] takes `&mut MeshSession`, so a shared session cannot be dialed
/// through `&self` directly. The handle holds the session behind a mutex: callers clone the
/// handle, and one dial runs at a time - the session's own rule that one path belongs to one
/// peer at a time.
#[derive(Clone)]
pub struct DialHandle {
    session: Arc<tokio::sync::Mutex<MeshSession>>,
}

impl DialHandle {
    /// Wrap a session for shared dialing. Take its [`ServeHalf`] first if it must also serve.
    pub fn new(session: MeshSession) -> Self {
        Self {
            session: Arc::new(tokio::sync::Mutex::new(session)),
        }
    }

    /// Reach `peer` and return a channel, exactly as [`MeshSession::connect`] does.
    pub async fn dial(&self, peer: &PeerId, now_ms: u64) -> Result<Channel, SessionError> {
        self.session.lock().await.connect(peer, now_ms).await
    }
}

/// The session's pin resolver: a mesh peer id **is** its public key.
///
/// There is no separate directory for a passive session: a hello that names a
/// key is verified against that same key. A peer id that is not an Ed25519
/// public key in hex resolves to nothing and is refused.
struct PeerKeyResolver;

impl PinResolver for PeerKeyResolver {
    fn resolve(&self, peer_id: &str) -> Option<PublicKey> {
        Identity::public_from_hex(peer_id).ok()
    }
}

/// A live frame channel to one peer, direct or relayed.
pub struct Channel {
    peer: PublicKey,
    peer_id: String,
    transport: Transport,
}

enum Transport {
    Direct(PeerSession),
    Relayed(RelayTlsSession),
}

impl fmt::Debug for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Channel")
            .field("peer", &keys::hex_encode(&self.peer))
            .field(
                "transport",
                &match &self.transport {
                    Transport::Direct(_) => "direct",
                    Transport::Relayed(_) => "relayed",
                },
            )
            .finish_non_exhaustive()
    }
}

impl Channel {
    /// The peer's pinned public key.
    pub fn peer(&self) -> PublicKey {
        self.peer
    }

    /// The peer's rendezvous name: its public key in hex.
    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }

    /// Whether this channel runs peer to peer (not through the relay).
    pub fn is_direct(&self) -> bool {
        matches!(&self.transport, Transport::Direct(_))
    }

    /// Send one frame.
    pub async fn send_frame(&mut self, frame: &Frame) -> Result<(), SessionError> {
        match &mut self.transport {
            Transport::Direct(session) => frame::write(session.send(), frame)
                .await
                .map_err(SessionError::from),
            Transport::Relayed(session) => {
                session.send_frame(frame).await.map_err(SessionError::from)
            }
        }
    }

    /// Read one frame.
    pub async fn recv_frame(&mut self) -> Result<Frame, SessionError> {
        match &mut self.transport {
            Transport::Direct(session) => frame::read(session.recv())
                .await
                .map_err(SessionError::from),
            Transport::Relayed(session) => session.recv_frame().await.map_err(SessionError::from),
        }
    }
}

/// The session's view of the caller's clock: the supplied instant, advanced by
/// the monotonic time the session actually spent waiting.
///
/// It is only ever compared to the deadlines `Path` handed back. It never turns
/// elapsed time into a decision of its own.
struct Clock {
    base_ms: u64,
    started: Instant,
}

impl Clock {
    fn new(base_ms: u64) -> Self {
        Self {
            base_ms,
            started: Instant::now(),
        }
    }

    fn now(&self) -> u64 {
        self.base_ms
            .saturating_add(u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX))
    }
}

/// What the rendezvous lookup produced before the path's deadline.
#[derive(Debug)]
enum Lookup {
    Candidates(Vec<SocketAddr>),
    TimedOut,
}

/// What one direct attempt produced.
enum DirectAttempt {
    /// Boxed: `PeerSession` grew with the hello's binding, and the other variants carry nothing.
    Open(Box<PeerSession>),
    Failed,
    TimedOut,
}

impl MeshSession {
    /// The relay the single-relay paths meet at, when one is configured.
    fn relay_addr(&self) -> Option<SocketAddr> {
        self.relays.first().copied()
    }

    /// The relay the next connect attempt starts from.
    fn relay_cursor(&self) -> usize {
        self.relay_cursor.load(Ordering::Relaxed)
    }

    /// Leave a relay that failed to pair: the next connect starts after it.
    fn advance_relay_cursor(&self) {
        self.relay_cursor.fetch_add(1, Ordering::Relaxed);
    }

    /// Probe the relay set from the cursor and return the relay to use.
    async fn choose_relay(&self) -> Option<SocketAddr> {
        choose_relay(&self.relays, self.relay_cursor()).await
    }

    /// Ask every broker where the peer said it was, bounded by the deadline
    /// `Path` armed for the rendezvous.
    ///
    /// The answers are unioned: the same peer is registered at more than one
    /// broker, and each broker holds the candidate list it was last given. The
    /// union is deduped by `(kind, address)`, kept in primary-broker order and
    /// capped at [`MAX_CANDIDATES`]. Any hit wins; every broker answering 404 is
    /// [`SessionError::UnknownPeer`]; when nothing answered and at least one
    /// exchange failed, the last typed transport error is returned. If the
    /// path's own deadline is what ran out, the answer is
    /// [`Lookup::TimedOut`] - the existing distinction between "the path ran
    /// out" and "one broker exchange did" is preserved.
    async fn lookup(
        &self,
        peer_id: &str,
        deadline_ms: u64,
        now: u64,
    ) -> Result<Lookup, SessionError> {
        let remaining = deadline_ms.saturating_sub(now);
        if remaining == 0 {
            // The path's rendezvous deadline is already due.
            return Ok(Lookup::TimedOut);
        }
        // Two bounds, and the smaller wins. The path's remaining time is the
        // fallback clock; the configured exchange timeout is the transport's
        // patience. Only the former is reachable as a `TimedOut` tick — a
        // transport timeout must not claim a path deadline that has not
        // passed, so it stays a typed error.
        let lookup_ms = remaining.min(self.lookup_timeout_ms.max(1));
        let at_path_deadline = lookup_ms == remaining;
        let started = Instant::now();
        let mut tasks = JoinSet::new();
        for index in self.brokers.attempt_order(now) {
            let registration = self.registration.clone();
            let broker = self.brokers.origin(index);
            let peer_id = peer_id.to_owned();
            tasks.spawn(async move {
                let answer = tokio::time::timeout(
                    Duration::from_millis(lookup_ms),
                    registration.lookup(&broker, &peer_id),
                )
                .await;
                (index, answer)
            });
        }
        let mut hits: Vec<(usize, Vec<Candidate>)> = Vec::new();
        let mut last_error: Option<RendezvousError> = None;
        let mut failed = 0usize;
        let mut timed_out = false;
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((index, Ok(Ok(candidates)))) => {
                    self.brokers.record_success(index);
                    hits.push((index, candidates));
                }
                // A 404 is a live broker with nothing to say: the endpoint is
                // healthy even when the peer is not there.
                Ok((index, Ok(Err(RendezvousError::UnknownPeer(_))))) => {
                    self.brokers.record_success(index);
                }
                Ok((index, Ok(Err(RendezvousError::Timeout)))) => {
                    self.brokers.record_failure(index, rendezvous::now_ms());
                    last_error = Some(RendezvousError::Timeout);
                    failed += 1;
                    timed_out = true;
                }
                Ok((index, Ok(Err(error)))) => {
                    self.brokers.record_failure(index, rendezvous::now_ms());
                    last_error = Some(error);
                    failed += 1;
                }
                Ok((index, Err(_elapsed))) => {
                    self.brokers.record_failure(index, rendezvous::now_ms());
                    last_error = Some(RendezvousError::Timeout);
                    failed += 1;
                    timed_out = true;
                }
                Err(_) => {
                    last_error = Some(RendezvousError::Malformed(
                        "a broker lookup task failed".to_owned(),
                    ));
                    failed += 1;
                }
            }
        }
        if !hits.is_empty() {
            hits.sort_by_key(|(index, _)| *index);
            let mut seen = HashSet::new();
            let mut addresses = Vec::new();
            for (_, candidates) in hits {
                for candidate in candidates {
                    if !seen.insert((candidate.kind.as_str(), candidate.addr.clone())) {
                        continue;
                    }
                    if candidate.kind != CandidateKind::Udp {
                        continue;
                    }
                    let Ok(address) = candidate.addr.parse() else {
                        continue;
                    };
                    if addresses.len() == MAX_CANDIDATES {
                        break;
                    }
                    addresses.push(address);
                }
            }
            return Ok(Lookup::Candidates(addresses));
        }
        if failed == 0 {
            // Every broker answered 404: nobody has the peer.
            return Err(SessionError::UnknownPeer(peer_id.to_owned()));
        }
        if at_path_deadline && (timed_out || started.elapsed() >= Duration::from_millis(remaining))
        {
            // The lookup ran out the path's own deadline, so this tick names an
            // instant that really happened.
            return Ok(Lookup::TimedOut);
        }
        Err(SessionError::Rendezvous(
            last_error.unwrap_or(RendezvousError::Timeout),
        ))
    }

    /// Try the direct path, under the deadline `Path` set.
    ///
    /// The role is a function of the two keys, not of who called first: the
    /// higher key is the QUIC/TLS client and dials the candidates; the lower
    /// key is the server and accepts, verifying the dialer's hello.
    async fn try_direct(
        &self,
        peer_key: &PublicKey,
        peer_id: &str,
        candidates: &[SocketAddr],
        deadline_ms: u64,
        clock: &Clock,
    ) -> DirectAttempt {
        if self.identity.public_bytes() > *peer_key {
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

    /// Pair through the relay and run TLS inside the splice.
    ///
    /// The relay is the floor: there is no fallback below it. Before dialling,
    /// this leaves a signed connect request at the broker naming the pair's
    /// relay session, so a serving peer that is not in `connect` can learn
    /// where to meet. The request's ttl is this side's patience for that
    /// meeting: if it passes with no serving peer, the result is
    /// [`SessionError::RequestExpired`], not a wait on the relay's own, longer
    /// pair timeout. The TLS roles are computed by
    /// [`RelayTlsSession::for_peer`] from the two keys, the same rule the
    /// direct attempt uses.
    async fn relay_channel(
        &self,
        peer_key: &PublicKey,
        peer_id: &str,
    ) -> Result<Channel, SessionError> {
        // The operator's rollback: one relay and the legacy random id.
        let relay_set = relay_set_enabled_from(std::env::var(RELAY_SET_ENV).ok().as_deref());
        let relay = if relay_set {
            self.choose_relay().await
        } else {
            self.relay_addr()
        }
        .ok_or(SessionError::RelayUnavailable)?;
        // THE SESSION ID IS RANDOM, not the two public keys concatenated. A derivable id let anyone
        // who can reach the relay open two connections under a pair's id and sit on the splice,
        // denying that pair the floor for as long as they cared to try. The id travels in the signed
        // request below, so the serving peer still learns it — from the requester, not from the keys.
        // In the set form the id also names the relay this pair meets on: the suffix is inside the
        // signed request, so a target can refuse a relay it does not configure.
        let session_id = if relay_set {
            relay_session_id(relay)
        } else {
            random_session_id()
        };

        // Publish the meeting before joining the relay: the serving peer
        // learns the session id only from this request, so the note must exist
        // before the dialer starts waiting for a counterpart. The same signed
        // note goes to every broker that answers, so a serving peer polling any
        // surviving broker can learn it.
        let request = self.leave_request_everywhere(peer_id, &session_id).await?;
        let patience = Duration::from_millis(request.ttl_ms).min(RELAY_PATIENCE);

        let stream =
            match tokio::time::timeout(patience, RelayClient::connect(relay, &session_id)).await {
                Ok(Ok(client)) => client.into_inner(),
                Ok(Err(error)) => {
                    // The relay never paired; the next connect starts at the next one.
                    if relay_set {
                        self.advance_relay_cursor();
                    }
                    return Err(SessionError::from(error));
                }
                Err(_) => {
                    if relay_set {
                        self.advance_relay_cursor();
                    }
                    return Err(SessionError::RequestExpired);
                }
            };

        // The server side of `for_peer` resolves the client's hex key; both
        // sessions already know that key, so one entry is the whole directory.
        let resolver = HashMap::from([(peer_id.to_owned(), *peer_key)]);
        let session = tokio::time::timeout(
            RELAY_PATIENCE,
            RelayTlsSession::for_peer(&self.identity, peer_key, stream, &resolver),
        )
        .await
        .map_err(|_| SessionError::RelayTimeout)?
        .map_err(SessionError::from)?;

        Ok(Channel {
            peer: *peer_key,
            peer_id: peer_id.to_owned(),
            transport: Transport::Relayed(session),
        })
    }

    /// Leave the same signed connect note at every reachable broker.
    ///
    /// The note is signed once, so every broker verifies identical bytes. One
    /// accepted note is enough to continue to the relay; a broker that answers
    /// 404 is alive (it simply has never seen the target) and is recorded as
    /// such, while a broker that fails the exchange is recorded in the shared
    /// health and retried by the next connect. When no broker took the note,
    /// the last transport error is returned if there was one, and
    /// [`SessionError::UnknownPeer`] only when every broker answered 404.
    async fn leave_request_everywhere(
        &self,
        peer_id: &str,
        session_id: &str,
    ) -> Result<ConnectRequest, SessionError> {
        let note = self
            .registration
            .signed_request(peer_id, session_id, REQUEST_TTL_MS)?;
        let mut tasks = JoinSet::new();
        for index in self.brokers.attempt_order(rendezvous::now_ms()) {
            let registration = self.registration.clone();
            let broker = self.brokers.origin(index);
            let note = note.clone();
            tasks.spawn(async move { (index, registration.leave_request(&broker, &note).await) });
        }
        let mut accepted = 0usize;
        let mut last_error: Option<RendezvousError> = None;
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((index, Ok(()))) => {
                    self.brokers.record_success(index);
                    accepted += 1;
                }
                Ok((index, Err(RendezvousError::UnknownPeer(_)))) => {
                    self.brokers.record_success(index);
                }
                Ok((index, Err(error))) => {
                    self.brokers.record_failure(index, rendezvous::now_ms());
                    last_error = Some(error);
                }
                Err(_) => {
                    last_error = Some(RendezvousError::Malformed(
                        "a broker request task failed".to_owned(),
                    ));
                }
            }
        }
        if accepted > 0 {
            return Ok(note);
        }
        match last_error {
            Some(error) => Err(SessionError::Rendezvous(error)),
            None => Err(SessionError::UnknownPeer(note.target_id.clone())),
        }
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

/// The legacy relay session id: 16 random bytes in hex.
///
/// It is random, not derived from the two public keys: a derivable id would let
/// anyone who can reach the relay sit on a pair's splice. The id travels in the
/// signed connect request, so the serving peer learns it from the requester.
fn random_session_id() -> String {
    let mut bytes = [0u8; 16];
    rand::fill(&mut bytes);
    keys::hex_encode(&bytes)
}

/// The environment flag that restores the legacy single-relay path.
const RELAY_SET_ENV: &str = "SUMMRISE_C2_RELAY_SET";

/// Whether the relay set is enabled: on unless the operator sets `0`.
///
/// The rollback is one relay and the legacy random session id, exactly the path
/// before this slice; nothing is deleted and an old target is unaffected.
fn relay_set_enabled_from(value: Option<&str>) -> bool {
    !matches!(value, Some("0"))
}

/// The relay session id for a set: the legacy random base plus the relay the
/// pair meets on.
///
/// The suffix travels inside the signed [`ConnectRequest`], so the requester's
/// key authenticates the relay choice. The relay treats the id as opaque bytes;
/// only the peers parse it. Worst case `[<45-char IPv6>]:65535` is 47 bytes, so
/// 32 + 1 + 47 = 80 is under the relay's 128-byte cap.
fn relay_session_id(relay: SocketAddr) -> String {
    format!("{}@{relay}", random_session_id())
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

/// Probe the relays in cursor order and return the first reachable one.
///
/// A probe is a bounded TCP connect ([`RelayClient::probe`]), so a dead relay
/// costs at most its bound instead of a pairing timeout. When none answers, the
/// first in order is returned: the pairing then fails typed and rotates the
/// cursor, which is better than claiming no relay is configured.
async fn choose_relay(relays: &[SocketAddr], start: usize) -> Option<SocketAddr> {
    let count = relays.len();
    if count == 0 {
        return None;
    }
    let start = start % count;
    for offset in 0..count {
        let relay = relays[(start + offset) % count];
        if RelayClient::probe(relay).await {
            return Some(relay);
        }
    }
    Some(relays[start])
}

/// How long one candidate gets out of the punch budget still remaining.
///
/// Equal shares, with a [`MIN_CANDIDATE_SLICE_MS`] floor. The floor is not
/// capped by the remaining budget: when the path's punch timeout is shorter
/// than one second per candidate, the attempt runs past it rather than giving
/// a candidate less time than a QUIC handshake may need. The caller reports
/// the deadline to `Path` only after the last slice.
fn candidate_slice_ms(remaining_ms: u64, candidates_left: usize) -> u64 {
    let left = u64::try_from(candidates_left).unwrap_or(u64::MAX).max(1);
    (remaining_ms / left).max(MIN_CANDIDATE_SLICE_MS)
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
mod tests {
    use std::future::Future;
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, UdpSocket};
    use tokio::sync::mpsc;
    use tokio::task::JoinHandle;
    use tokio::time::timeout;

    use super::*;
    use crate::broker::Broker;
    use crate::frame::{Frame, Kind};
    use crate::hello::{Challenge, Hello};
    use crate::relay::RelayServer;
    use crate::rendezvous::{now_ms, Candidate, CandidateKind};

    const PATIENCE: Duration = Duration::from_secs(10);
    const DIRECT_TIMEOUT_MS: u64 = 2_000;
    /// Long enough for a direct attempt to fail, short enough to keep the
    /// fallback test fast.
    const FALLBACK_TIMEOUT_MS: u64 = 300;
    /// The handshake deadline a served session uses in these tests. It is the
    /// production-shaped value, not a tiny test one, because the point of the
    /// stalled-connection test is that the real peer gets through well inside
    /// the window a device would actually use.
    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

    fn loopback() -> SocketAddr {
        "127.0.0.1:0".parse().expect("a loopback address")
    }

    /// Start a real broker on an ephemeral loopback port.
    async fn start_broker() -> String {
        let listener = TcpListener::bind(loopback())
            .await
            .expect("a loopback listener");
        let address = listener.local_addr().expect("the bound address");
        tokio::spawn(async move {
            axum::serve(listener, Broker::new().router())
                .await
                .expect("the test broker serves");
        });
        format!("http://{address}")
    }

    /// A broker that answers `POST /register` (so a session can join) and
    /// never answers anything else. It holds the connection open, so a lookup
    /// times out at its transport bound instead of being refused.
    async fn start_stalling_broker() -> String {
        let listener = TcpListener::bind(loopback())
            .await
            .expect("a loopback listener");
        let address = listener.local_addr().expect("the bound address");
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    continue;
                };
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buffer = [0u8; 4096];
                    let header_end = loop {
                        let read = match stream.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => read,
                        };
                        request.extend_from_slice(&buffer[..read]);
                        if let Some(end) =
                            request.windows(4).position(|window| window == b"\r\n\r\n")
                        {
                            break end + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&request[..header_end]).to_ascii_lowercase();
                    let content_length = head
                        .lines()
                        .find_map(|line| {
                            line.strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    while request.len() < header_end + content_length {
                        let read = match stream.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => read,
                        };
                        request.extend_from_slice(&buffer[..read]);
                    }
                    if request.starts_with(b"POST /register ") {
                        let _ = stream
                            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                            .await;
                    } else {
                        // Never answer. Holding the stream open is what makes
                        // the client's own bound the only way out.
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                });
            }
        });
        format!("http://{address}")
    }

    /// Start a real relay on an ephemeral loopback port.
    async fn start_relay() -> SocketAddr {
        let server = RelayServer::bind(loopback(), Duration::from_secs(5))
            .await
            .expect("a relay");
        let address = server.local_addr();
        tokio::spawn(async move { server.run().await });
        address
    }

    fn config(broker: &str, relay: Option<SocketAddr>, punch_timeout_ms: u64) -> MeshConfig {
        MeshConfig {
            brokers: vec![BrokerEndpoint::parse(broker).expect("a broker endpoint")],
            relays: relay.into_iter().collect(),
            bind: loopback(),
            stun_server: None,
            punch_timeout_ms,
            lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
            broker_trust: BrokerTrust::default(),
        }
    }

    /// The same config with an explicit relay set, in preference order.
    fn config_with_relays(
        broker: &str,
        relays: Vec<SocketAddr>,
        punch_timeout_ms: u64,
    ) -> MeshConfig {
        MeshConfig {
            relays,
            ..config(broker, None, punch_timeout_ms)
        }
    }

    /// An address that refuses connections: bound once, then closed.
    async fn start_dead_relay() -> SocketAddr {
        let listener = TcpListener::bind(loopback())
            .await
            .expect("a loopback listener");
        let address = listener.local_addr().expect("the bound address");
        drop(listener);
        address
    }

    /// A fake STUN reflector: it answers one binding request with the source
    /// address it saw, which is what a real reflector does.
    ///
    /// It is a thread, not a tokio task, because `join` does the exchange on a
    /// blocking socket; a task on the test's current-thread runtime would not
    /// get to run until the exchange had already timed out. The thread is
    /// detached and gives up after ten seconds, so a join that never asks (the
    /// red half of this feature's TDD) cannot wedge the test process.
    fn start_stun_reflector() -> SocketAddr {
        start_stun_reflector_with(None)
    }

    /// A reflector that reports `mapped` instead of the source it saw, for the
    /// case where the bound address and the reflection differ.
    fn start_stun_reflector_with(mapped: Option<SocketAddr>) -> SocketAddr {
        let reflector = std::net::UdpSocket::bind(loopback()).expect("a reflector");
        let address = reflector.local_addr().expect("the reflector's address");
        std::thread::spawn(move || {
            reflector
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("a read timeout on the reflector");
            let mut buffer = [0u8; 1500];
            let Ok((len, peer)) = reflector.recv_from(&mut buffer) else {
                return;
            };
            assert_eq!(len, 20, "a binding request carries no attributes");
            let transaction_id: crate::stun::TransactionId =
                buffer[8..20].try_into().expect("a transaction id");
            let response = binding_response_for(&transaction_id, mapped.unwrap_or(peer));
            let _ = reflector.send_to(&response, peer);
        });
        address
    }

    /// Build a binding success response for `mapped`, as a reflector would.
    fn binding_response_for(
        transaction_id: &crate::stun::TransactionId,
        mapped: SocketAddr,
    ) -> Vec<u8> {
        let SocketAddr::V4(address) = mapped else {
            panic!("the test reflector only reflects IPv4");
        };
        let mut value = vec![0u8, 0x01];
        value.extend_from_slice(
            &(address.port() ^ (crate::stun::MAGIC_COOKIE >> 16) as u16).to_be_bytes(),
        );
        value.extend_from_slice(
            &(u32::from(*address.ip()) ^ crate::stun::MAGIC_COOKIE).to_be_bytes(),
        );

        let mut response = Vec::with_capacity(20 + 4 + value.len());
        response.extend_from_slice(&0x0101u16.to_be_bytes()); // binding success
        response.extend_from_slice(&((4 + value.len()) as u16).to_be_bytes());
        response.extend_from_slice(&crate::stun::MAGIC_COOKIE.to_be_bytes());
        response.extend_from_slice(transaction_id);
        response.extend_from_slice(&0x0020u16.to_be_bytes()); // XOR-MAPPED-ADDRESS
        response.extend_from_slice(&(value.len() as u16).to_be_bytes());
        response.extend_from_slice(&value);
        response
    }

    #[tokio::test]
    async fn join_publishes_only_the_reflected_candidate_when_the_bind_is_unspecified() {
        let broker = start_broker().await;
        let reflector = start_stun_reflector();
        let identity = Identity::generate();
        let peer = identity.public_hex();
        let config = MeshConfig {
            brokers: vec![BrokerEndpoint::parse(&broker).expect("a broker endpoint")],
            relays: Vec::new(),
            bind: "0.0.0.0:0".parse().expect("a wildcard bind"),
            stun_server: Some(reflector),
            punch_timeout_ms: DIRECT_TIMEOUT_MS,
            lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
            broker_trust: BrokerTrust::default(),
        };

        let session = MeshSession::join(identity, config)
            .await
            .expect("the join succeeds");

        let bound = session.endpoint.local_addr().expect("the bound address");
        assert!(
            bound.ip().is_unspecified(),
            "the fixture must bind the wildcard, got {bound}"
        );
        let reflected = SocketAddr::new(
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            bound.port(),
        );
        assert_eq!(
            session.candidates.len(),
            1,
            "an unspecified bound address is never a candidate: {:?}",
            session.candidates
        );
        assert_eq!(
            session.candidates[0].addr,
            reflected.to_string(),
            "the reflection is the socket's own address on loopback"
        );
        assert_eq!(session.candidates[0].kind, CandidateKind::Udp);

        let published = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
            .lookup(&broker, &peer)
            .await
            .expect("the registration is fresh");
        assert_eq!(
            published
                .iter()
                .map(|candidate| candidate.addr.clone())
                .collect::<Vec<_>>(),
            vec![reflected.to_string()],
            "the broker holds what the session published"
        );
    }

    #[tokio::test]
    async fn join_publishes_the_bound_address_and_a_different_reflection() {
        let broker = start_broker().await;
        let reflected: SocketAddr = "192.0.2.9:54321".parse().expect("a reflected address");
        let reflector = start_stun_reflector_with(Some(reflected));
        let config = MeshConfig {
            brokers: vec![BrokerEndpoint::parse(&broker).expect("a broker endpoint")],
            relays: Vec::new(),
            bind: loopback(),
            stun_server: Some(reflector),
            punch_timeout_ms: DIRECT_TIMEOUT_MS,
            lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
            broker_trust: BrokerTrust::default(),
        };

        let session = MeshSession::join(Identity::generate(), config)
            .await
            .expect("the join succeeds");

        let bound = session.endpoint.local_addr().expect("the bound address");
        assert!(!bound.ip().is_unspecified());
        assert_eq!(
            session.candidates.len(),
            2,
            "a specified bound address and a different reflection are both candidates: {:?}",
            session.candidates
        );
        assert_eq!(session.candidates[0].addr, bound.to_string());
        assert_eq!(session.candidates[1].addr, reflected.to_string());
    }

    #[tokio::test]
    async fn join_without_a_stun_server_publishes_only_the_bound_address() {
        let broker = start_broker().await;
        let session = MeshSession::join(
            Identity::generate(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the join succeeds");

        let bound = session.endpoint.local_addr().expect("the bound address");
        assert_eq!(session.candidates.len(), 1);
        assert_eq!(session.candidates[0].addr, bound.to_string());
    }

    #[tokio::test]
    async fn a_silent_stun_server_does_not_fail_the_join() {
        let broker = start_broker().await;
        let silent = std::net::UdpSocket::bind(loopback()).expect("a silent reflector");
        let server = silent.local_addr().expect("its address");
        let config = MeshConfig {
            brokers: vec![BrokerEndpoint::parse(&broker).expect("a broker endpoint")],
            relays: Vec::new(),
            bind: "0.0.0.0:0".parse().expect("a wildcard bind"),
            stun_server: Some(server),
            punch_timeout_ms: DIRECT_TIMEOUT_MS,
            lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
            broker_trust: BrokerTrust::default(),
        };

        let started = Instant::now();
        let session = MeshSession::join(Identity::generate(), config)
            .await
            .expect("a silent STUN server must not fail the join");
        let elapsed = started.elapsed();

        assert!(
            elapsed >= Duration::from_millis(1_900),
            "the join must wait out the reflector's two-second deadline, took {elapsed:?}"
        );
        // The upper bound was 2.5 s and flaked under full-workspace parallel
        // load (L2832 observed 2.79 s in an otherwise passing join): the
        // wall clock wraps the whole join, so scheduler delays anywhere in
        // it inflate the total past the STUN timeout itself. 5 s still
        // catches a join that hangs far past the reflector's 2 s deadline
        // (STUN_TIMEOUT) without punishing a merely loaded machine.
        assert!(
            elapsed < Duration::from_millis(5_000),
            "the STUN wait must not run far past two seconds, took {elapsed:?}"
        );
        assert_eq!(
            session.candidates.len(),
            1,
            "a silent reflector falls back to the local address the kernel would use to reach it: {:?}",
            session.candidates
        );
        let bound = session.endpoint.local_addr().expect("the bound address");
        assert!(bound.ip().is_unspecified());
        let expected = SocketAddr::new(
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            bound.port(),
        );
        assert_eq!(
            session.candidates[0].addr,
            expected.to_string(),
            "the fallback is the route's local IP with the QUIC socket's own port"
        );
    }

    #[tokio::test]
    async fn an_unspecified_bind_without_stun_publishes_no_candidates() {
        let broker = start_broker().await;
        let identity = Identity::generate();
        let peer = identity.public_hex();
        let config = MeshConfig {
            brokers: vec![BrokerEndpoint::parse(&broker).expect("a broker endpoint")],
            relays: Vec::new(),
            bind: "0.0.0.0:0".parse().expect("a wildcard bind"),
            stun_server: None,
            punch_timeout_ms: DIRECT_TIMEOUT_MS,
            lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
            broker_trust: BrokerTrust::default(),
        };

        let session = MeshSession::join(identity, config)
            .await
            .expect("the join succeeds");

        assert!(
            session.candidates.is_empty(),
            "0.0.0.0 is not an address a peer can dial: {:?}",
            session.candidates
        );
        let published = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
            .lookup(&broker, &peer)
            .await
            .expect("the registration is fresh");
        assert!(
            published.is_empty(),
            "nothing usable is published, so the peer's punch fails and the relay is the floor"
        );
    }

    /// Two identities with the direct roles decided: the higher key dials, the
    /// lower key accepts.
    fn dialer_and_listener() -> (Identity, Identity) {
        loop {
            let first = Identity::generate();
            let second = Identity::generate();
            if first.public_bytes() > second.public_bytes() {
                return (first, second);
            }
        }
    }

    fn frame(kind: Kind, id: u64) -> Frame {
        Frame {
            kind,
            id,
            payload: json!({"echo": "mesh", "binary": [0, 1, 2, 255]}),
        }
    }

    /// A peer whose key is higher than the listener's, so it is the QUIC dialer
    /// in a `serve` + `connect` pair.
    fn dialer_for(listener: &PublicKey) -> Identity {
        loop {
            let identity = Identity::generate();
            if identity.public_bytes() > *listener {
                return identity;
            }
        }
    }

    /// Serve every frame back as a response until the peer disconnects.
    async fn echo_frames(mut channel: Channel) {
        while let Ok(frame) = channel.recv_frame().await {
            let response = Frame {
                kind: Kind::Res,
                id: frame.id,
                payload: frame.payload,
            };
            if channel.send_frame(&response).await.is_err() {
                return;
            }
        }
    }

    /// Run `serve` in its own task. The session is shared because `serve`
    /// borrows it while the test drives `connect` on the other session.
    fn spawn_serve<H, Fut>(
        session: &Arc<MeshSession>,
        handler: H,
    ) -> JoinHandle<Result<(), SessionError>>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let session = Arc::clone(session);
        tokio::spawn(async move { session.serve(HANDSHAKE_TIMEOUT, handler).await })
    }

    /// The cap-taking twin of [`spawn_serve`]: a test that needs a small session cap.
    fn spawn_serve_with_cap<H, Fut>(
        session: &Arc<MeshSession>,
        handler: H,
        cap: usize,
    ) -> JoinHandle<Result<(), SessionError>>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let session = Arc::clone(session);
        tokio::spawn(async move {
            session
                .serve_with_cap(HANDSHAKE_TIMEOUT, handler, cap)
                .await
        })
    }

    /// Send one request over `channel` and check the echoed response.
    async fn echo_once(channel: &mut Channel, id: u64) {
        let request = frame(Kind::Req, id);
        channel
            .send_frame(&request)
            .await
            .expect("the request goes out");
        let response = timeout(PATIENCE, channel.recv_frame())
            .await
            .expect("the echo timed out")
            .expect("the echo arrives");
        assert_eq!(response.kind, Kind::Res);
        assert_eq!(response.id, id);
        assert_eq!(response.payload, request.payload);
    }

    #[test]
    fn the_punch_budget_is_split_equally_across_candidates_with_a_floor() {
        assert_eq!(candidate_slice_ms(4_000, 2), 2_000);
        assert_eq!(candidate_slice_ms(3_000, 2), 1_500);
        assert_eq!(
            candidate_slice_ms(2_000, 3),
            MIN_CANDIDATE_SLICE_MS,
            "no candidate gets less than the floor, even from a budget too small to divide"
        );
        assert_eq!(
            candidate_slice_ms(500, 1),
            MIN_CANDIDATE_SLICE_MS,
            "a short punch budget still gives a single candidate a real handshake window"
        );
    }

    #[tokio::test]
    async fn a_served_session_accepts_a_connect_and_echoes() {
        let broker = start_broker().await;
        let (dialer_identity, listener_identity) = dialer_and_listener();
        let dialer_peer = dialer_identity.public_hex();
        let listener_peer = listener_identity.public_hex();

        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config(&broker, None, DIRECT_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
        let serve = spawn_serve(&listener, move |peer_id, channel| {
            let seen_tx = seen_tx.clone();
            async move {
                let _ = seen_tx.send(peer_id);
                echo_frames(channel).await;
            }
        });

        let mut dialer = MeshSession::join(
            dialer_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");

        let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
            .await
            .expect("the connect timed out")
            .expect("the served session accepts the dialer");

        assert!(channel.is_direct());
        assert_eq!(channel.peer(), listener_identity.public_bytes());
        assert_eq!(dialer.path(), PathState::Direct);

        let seen = timeout(PATIENCE, seen_rx.recv())
            .await
            .expect("the handler was never called")
            .expect("the handler reports the peer");
        assert_eq!(
            seen, dialer_peer,
            "the handler gets the dialer's canonical hex id"
        );

        echo_once(&mut channel, 7).await;
        serve.abort();
    }

    /// The entry device must serve mesh and dial a target from one identity. A second session
    /// with the same key is not a workaround: broker registration and the one-shot request inbox
    /// are per peer id, so the two sessions would steal each other's connect notes. The serve
    /// half is detached instead, and the session itself stays free to dial.
    #[tokio::test]
    async fn a_serving_session_can_dial_on_the_same_identity() {
        let broker = start_broker().await;
        let (dialer_identity, listener_identity) = dialer_and_listener();
        let listener_peer = listener_identity.public_hex();

        let mut dialer =
            MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
                .await
                .expect("the dialer joins");
        // Detaching the serve half is what leaves the session free for `connect`.
        let dialer_half = dialer.serve_half();
        let dialer_serving = tokio::spawn(async move {
            dialer_half
                .serve(HANDSHAKE_TIMEOUT, |_peer, channel| async move {
                    echo_frames(channel).await;
                })
                .await
        });

        let listener = Arc::new(
            MeshSession::join(listener_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
                .await
                .expect("the listener joins"),
        );
        let listener_serving = spawn_serve(&listener, |_peer, channel| async move {
            echo_frames(channel).await;
        });

        let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
            .await
            .expect("the connect timed out")
            .expect("a session whose serve half runs elsewhere still dials");
        assert!(channel.is_direct());
        echo_once(&mut channel, 7).await;

        dialer_serving.abort();
        listener_serving.abort();
    }

    /// The shared half of that split: many request handlers dial through one handle while the
    /// serve half runs, and the handle serializes them over the session's one path.
    #[tokio::test]
    async fn a_dial_handle_dials_while_the_serve_half_runs() {
        let broker = start_broker().await;
        let (dialer_identity, listener_identity) = dialer_and_listener();
        let listener_peer = listener_identity.public_hex();

        let dialer = MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
            .await
            .expect("the dialer joins");
        let dialer_half = dialer.serve_half();
        let dialer_serving = tokio::spawn(async move {
            dialer_half
                .serve(HANDSHAKE_TIMEOUT, |_peer, channel| async move {
                    echo_frames(channel).await;
                })
                .await
        });
        let handle = DialHandle::new(dialer);

        let listener = Arc::new(
            MeshSession::join(listener_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
                .await
                .expect("the listener joins"),
        );
        let listener_serving = spawn_serve(&listener, |_peer, channel| async move {
            echo_frames(channel).await;
        });

        // Two handlers, one handle: the second dial waits for the first path, and both work.
        let first = {
            let handle = handle.clone();
            let peer = listener_peer.clone();
            tokio::spawn(async move { handle.dial(&peer, now_ms()).await })
        };
        let first = timeout(PATIENCE, first)
            .await
            .expect("the first dial task timed out")
            .expect("the first dial task joins")
            .expect("the first dial opens");
        let second = timeout(PATIENCE, handle.dial(&listener_peer, now_ms()))
            .await
            .expect("the second dial timed out")
            .expect("the second dial opens after the first");
        drop(first);
        drop(second);

        dialer_serving.abort();
        listener_serving.abort();
    }

    /// A ttl longer than the broker's maximum is clamped, not refused: the join succeeds and the
    /// registration lives as long as the broker allows.
    #[tokio::test]
    async fn a_join_clamps_a_ttl_longer_than_the_broker_allows() {
        let broker = start_broker().await;
        let (identity, _) = dialer_and_listener();
        let session = MeshSession::join_with_ttl(
            identity,
            config(&broker, None, DIRECT_TIMEOUT_MS),
            crate::broker::MAX_REGISTRATION_TTL_MS + 60_000,
            1_000,
        )
        .await
        .expect("the broker must not refuse the clamped registration");
        drop(session);
    }

    /// **THE CAP IS TAKEN BEFORE THE HANDSHAKE AND HELD FOR THE SESSION'S LIFE.** A dialer that
    /// connects and then says nothing still occupies a served slot; the next dialer is refused, and
    /// the slot frees when that handler ends.
    #[tokio::test]
    async fn a_serve_loop_at_its_session_cap_refuses_a_new_peer() {
        let broker = start_broker().await;
        let (first_identity, listener_identity) = dialer_and_listener();
        let listener_peer = listener_identity.public_hex();
        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config(&broker, None, DIRECT_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        // The handler holds its slot for 300 ms: a slow dialer, deterministic, with no notification
        // race between the test and the runtime.
        let serve = spawn_serve_with_cap(
            &listener,
            |_peer_id, _channel| async move {
                tokio::time::sleep(Duration::from_millis(300)).await;
            },
            1,
        );

        let mut first = MeshSession::join(first_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
            .await
            .expect("the first dialer joins");
        let _held = timeout(PATIENCE, first.connect(&listener_peer, now_ms()))
            .await
            .expect("the first connect timed out")
            .expect("the only slot is free");

        // A SECOND identity, so the refusal is about the slot and not about reusing a session.
        let mut second = MeshSession::join(
            Identity::generate(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the second dialer joins");
        let refused = timeout(PATIENCE, second.connect(&listener_peer, now_ms())).await;
        assert!(
            matches!(refused, Ok(Err(_))),
            "the cap must refuse the second session: {refused:?}"
        );

        // The slot is LIVE, not a permanent refusal: once the handler returns, a new QUIC connection
        // is admitted. This probes the CAP, not the path machinery: a raw endpoint connect completes
        // only if the serve loop took the freed permit (a refusal drops the incoming before the
        // handshake).
        tokio::time::sleep(Duration::from_millis(500)).await;
        let listener_addr = listener
            .endpoint
            .local_addr()
            .expect("the listener's bound address");
        let probe =
            MeshEndpoint::client(Identity::generate(), loopback()).expect("a probe endpoint");
        let connected = timeout(
            PATIENCE,
            probe.connect(listener_addr, Some(listener_identity.public_bytes())),
        )
        .await
        .expect("the probe timed out");
        assert!(
            connected.is_ok(),
            "the freed slot admits a new connection: {:?}",
            connected.err()
        );
        serve.abort();
    }

    #[tokio::test]
    async fn a_stalled_connection_is_closed_at_the_deadline_and_the_next_connect_succeeds() {
        let broker = start_broker().await;
        let (dialer_identity, listener_identity) = dialer_and_listener();
        let listener_peer = listener_identity.public_hex();
        let listener_key = listener_identity.public_bytes();

        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config(&broker, None, DIRECT_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        let serve = spawn_serve(&listener, |_peer_id, channel| echo_frames(channel));
        let listener_addr = listener
            .endpoint
            .local_addr()
            .expect("the listener's bound address");

        // A stranger completes the QUIC/TLS handshake and reads this
        // connection's challenge, then sends no hello. It holds both stream
        // halves open, so only the listener's deadline can end it.
        let stranger =
            MeshEndpoint::client(Identity::generate(), loopback()).expect("a stranger endpoint");
        let connection = timeout(
            PATIENCE,
            stranger.connect(listener_addr, Some(listener_key)),
        )
        .await
        .expect("the transport handshake timed out")
        .expect("the transport handshake completes");
        let (_send, mut recv) = timeout(HANDSHAKE_TIMEOUT, connection.accept_bi())
            .await
            .expect("the listener never opened its session stream")
            .expect("the listener opens the session stream");
        let _challenge = timeout(HANDSHAKE_TIMEOUT, frame::read(&mut recv))
            .await
            .expect("the listener's challenge timed out")
            .expect("the listener's challenge arrives");

        // The real dialer arrives while the stranger is still stalled. If the
        // accept loop waited on the stranger, this would not finish until the
        // deadline; it must finish well inside it.
        let mut dialer = MeshSession::join(
            dialer_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");
        let started = Instant::now();
        let mut channel = timeout(
            Duration::from_secs(2),
            dialer.connect(&listener_peer, now_ms()),
        )
        .await
        .expect("a stalled stranger must not block the next connection")
        .expect("the real peer gets a direct channel");
        assert!(channel.is_direct());
        assert!(
            started.elapsed() < HANDSHAKE_TIMEOUT,
            "the legitimate handshake took {:?}, which is not inside the listener's deadline",
            started.elapsed()
        );

        // The stranger is closed at that deadline rather than left hanging.
        let reason = timeout(
            HANDSHAKE_TIMEOUT + Duration::from_secs(2),
            connection.closed(),
        )
        .await
        .expect("the stalled connection was never closed");
        assert!(
            matches!(reason, quinn::ConnectionError::ApplicationClosed(_)),
            "the listener must close a stalled handshake with an application close, got {reason:?}"
        );

        echo_once(&mut channel, 21).await;
        serve.abort();
    }

    #[tokio::test]
    async fn a_refused_hello_does_not_stop_serve() {
        let broker = start_broker().await;
        let (dialer_identity, listener_identity) = dialer_and_listener();
        let listener_peer = listener_identity.public_hex();
        let listener_key = listener_identity.public_bytes();
        let dialer_peer = dialer_identity.public_hex();

        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config(&broker, None, DIRECT_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        let serve = spawn_serve(&listener, |_peer_id, channel| echo_frames(channel));
        let listener_addr = listener
            .endpoint
            .local_addr()
            .expect("the listener's bound address");

        // The raw client names the real dialer but signs with another key, so
        // the pin resolves and the signature does not verify.
        let forger = MeshEndpoint::client(Identity::generate(), loopback())
            .expect("a forged-hello endpoint");
        let connection = timeout(PATIENCE, forger.connect(listener_addr, Some(listener_key)))
            .await
            .expect("the transport handshake timed out")
            .expect("the transport handshake completes");
        let (mut send, mut recv) = timeout(HANDSHAKE_TIMEOUT, connection.accept_bi())
            .await
            .expect("the listener never opened its session stream")
            .expect("the listener opens the session stream");
        let challenge_frame = timeout(HANDSHAKE_TIMEOUT, frame::read(&mut recv))
            .await
            .expect("the challenge timed out")
            .expect("the challenge arrives");
        let challenge = Challenge::from_frame(&challenge_frame).expect("a challenge frame");
        let binding = crate::endpoint::connection_binding(&connection)
            .expect("the live connection exports a binding");
        let forged = Hello::sign(
            &Identity::generate(),
            dialer_peer.as_str(),
            &challenge,
            &binding,
        );
        frame::write(&mut send, &forged.to_frame().expect("a hello frame"))
            .await
            .expect("the forged hello goes out");

        let reason = timeout(HANDSHAKE_TIMEOUT, connection.closed())
            .await
            .expect("the refused connection was never closed");
        assert!(
            matches!(reason, quinn::ConnectionError::ApplicationClosed(_)),
            "a bad hello must be closed, got {reason:?}"
        );

        // The refusal happened in one connection's task; the loop still serves.
        let mut dialer = MeshSession::join(
            dialer_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");
        let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
            .await
            .expect("the connect after a refused hello timed out")
            .expect("the real peer is served after a refused hello");
        assert!(channel.is_direct());
        echo_once(&mut channel, 22).await;

        serve.abort();
    }

    #[tokio::test]
    async fn a_blackholed_first_candidate_still_opens_directly_via_the_second() {
        let broker = start_broker().await;
        let (dialer_identity, listener_identity) = dialer_and_listener();
        let listener_peer = listener_identity.public_hex();
        let listener_key = listener_identity.public_bytes();

        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config(&broker, None, DIRECT_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        let serve = spawn_serve(&listener, |_peer_id, channel| echo_frames(channel));

        let live = listener
            .endpoint
            .local_addr()
            .expect("the listener's bound address");
        // A bound UDP socket that reads nothing: QUIC's handshake packets
        // reach the kernel and go no further, so this candidate is a black
        // hole rather than a port that refuses.
        let blackhole = UdpSocket::bind(loopback())
            .await
            .expect("a bound, silent UDP socket");
        let blackhole_addr = blackhole.local_addr().expect("the silent address");
        Rendezvous::new(
            listener_identity.clone(),
            vec![
                Candidate::new(CandidateKind::Udp, blackhole_addr.to_string(), now_ms()),
                Candidate::new(CandidateKind::Udp, live.to_string(), now_ms()),
            ],
            REGISTRATION_TTL_MS,
        )
        .register(&broker)
        .await
        .expect("the two candidates are registered");

        let mut dialer = MeshSession::join(dialer_identity.clone(), config(&broker, None, 3_000))
            .await
            .expect("the dialer joins");

        let started = Instant::now();
        let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
            .await
            .expect("the two-candidate connect timed out")
            .expect("the live second candidate opens a direct channel");

        assert!(channel.is_direct());
        assert_eq!(channel.peer(), listener_key);
        assert_eq!(dialer.path(), PathState::Direct);
        assert!(
            started.elapsed() >= Duration::from_millis(MIN_CANDIDATE_SLICE_MS),
            "the blackholed first candidate must get its own slice before the \
             second is tried, not be abandoned immediately"
        );

        echo_once(&mut channel, 33).await;
        serve.abort();
        drop(blackhole);
    }

    #[tokio::test]
    async fn a_connect_dropped_at_the_punch_does_not_wedge_the_next_one() {
        let broker = start_broker().await;
        let (dialer_identity, listener_identity) = dialer_and_listener();
        let listener_peer = listener_identity.public_hex();

        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config(&broker, None, DIRECT_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        let serve = spawn_serve(&listener, |_peer_id, channel| echo_frames(channel));
        let live = listener
            .endpoint
            .local_addr()
            .expect("the listener's bound address");

        // A bound UDP socket that reads nothing: the first connect enters the
        // punch and stays there until its future is dropped.
        let blackhole = UdpSocket::bind(loopback())
            .await
            .expect("a bound, silent UDP socket");
        Rendezvous::new(
            listener_identity.clone(),
            vec![Candidate::new(
                CandidateKind::Udp,
                blackhole
                    .local_addr()
                    .expect("the silent address")
                    .to_string(),
                now_ms(),
            )],
            REGISTRATION_TTL_MS,
        )
        .register(&broker)
        .await
        .expect("the black hole is registered");

        let mut dialer =
            MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
                .await
                .expect("the dialer joins");

        // `timeout` drops the connect future inside the punch — the same thing
        // a caller's own deadline does.
        let cancelled = timeout(
            Duration::from_millis(200),
            dialer.connect(&listener_peer, now_ms()),
        )
        .await;
        assert!(
            cancelled.is_err(),
            "the first connect must still be punching when it is dropped"
        );
        assert_eq!(
            dialer.path(),
            PathState::Punching,
            "the dropped attempt must have reached the punch"
        );

        // The peer is now reachable at its live address. A path that treats a
        // cancelled punch as terminal answers `Stalled(Punching)` here instead.
        Rendezvous::new(
            listener_identity,
            vec![Candidate::new(
                CandidateKind::Udp,
                live.to_string(),
                now_ms(),
            )],
            REGISTRATION_TTL_MS,
        )
        .register(&broker)
        .await
        .expect("the live candidate is registered");

        let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
            .await
            .expect("the reconnect after a cancelled punch timed out")
            .expect("a cancelled punch must not wedge the path");
        assert!(channel.is_direct());
        assert_eq!(dialer.path(), PathState::Direct);

        echo_once(&mut channel, 81).await;
        serve.abort();
        drop(blackhole);
    }

    #[tokio::test]
    async fn serve_keeps_serving_a_second_peer_after_the_first_disconnects() {
        let broker = start_broker().await;
        let listener_identity = Identity::generate();
        let listener_peer = listener_identity.public_hex();
        let listener_key = listener_identity.public_bytes();

        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config(&broker, None, DIRECT_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
        let serve = spawn_serve(&listener, move |peer_id, channel| {
            let seen_tx = seen_tx.clone();
            async move {
                let _ = seen_tx.send(peer_id);
                echo_frames(channel).await;
            }
        });

        let first_identity = dialer_for(&listener_key);
        let first_peer = first_identity.public_hex();
        let mut first_session = MeshSession::join(
            first_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the first dialer joins");
        let mut first = timeout(PATIENCE, first_session.connect(&listener_peer, now_ms()))
            .await
            .expect("the first connect timed out")
            .expect("the first peer gets a channel");
        echo_once(&mut first, 41).await;
        assert_eq!(
            timeout(PATIENCE, seen_rx.recv())
                .await
                .expect("the first handler was never called")
                .as_deref(),
            Some(first_peer.as_str())
        );
        drop(first);
        tokio::time::sleep(Duration::from_millis(50)).await;

        let second_identity = dialer_for(&listener_key);
        let second_peer = second_identity.public_hex();
        let mut second_session = MeshSession::join(
            second_identity.clone(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the second dialer joins");
        let mut second = timeout(PATIENCE, second_session.connect(&listener_peer, now_ms()))
            .await
            .expect("the second connect timed out")
            .expect("the second peer gets a channel after the first disconnects");
        assert!(second.is_direct());
        echo_once(&mut second, 42).await;
        assert_eq!(
            timeout(PATIENCE, seen_rx.recv())
                .await
                .expect("the second handler was never called")
                .as_deref(),
            Some(second_peer.as_str())
        );

        serve.abort();
    }

    #[tokio::test]
    async fn a_dead_candidate_falls_back_to_the_relay_and_echoes() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer_identity, listener_identity) = dialer_and_listener();
        let dialer_peer = dialer_identity.public_hex();
        let listener_peer = listener_identity.public_hex();

        let mut dialer = MeshSession::join(
            dialer_identity.clone(),
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");
        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        // THE SHAPE THE PRODUCT HAS: a device serves, it does not dial. The session id is random and
        // travels in the signed request, so the serving side can only learn it by consuming that
        // request — which is exactly what `serve` does. Two dialers in the same room was only ever
        // possible because the id was derivable from the keys.
        let served = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let serving = {
            let served = std::sync::Arc::clone(&served);
            spawn_serve(&listener, move |_peer, channel| {
                let served = std::sync::Arc::clone(&served);
                async move {
                    let mut kept = served.lock().await;
                    kept.push(channel.peer_id().to_owned());
                }
            })
        };

        // The listener still answers on its bound address, but its published
        // candidate is a UDP socket that reads nothing: the dialer's QUIC
        // handshake can never complete, so the punch must time out.
        let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
        Rendezvous::new(
            listener_identity.clone(),
            vec![Candidate::new(
                CandidateKind::Udp,
                dead.local_addr().expect("the dead address").to_string(),
                now_ms(),
            )],
            REGISTRATION_TTL_MS,
        )
        .register(&broker)
        .await
        .expect("the dead candidate is registered");

        let dialer_channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
            .await
            .expect("the relay connect timed out")
            .expect("the dialer falls back to the relay");

        assert_eq!(dialer.path(), PathState::Relayed);
        assert!(!dialer_channel.is_direct());

        // The serving side joined the room named in the request and accepted the session.
        timeout(PATIENCE, async {
            loop {
                if !served.lock().await.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the listener serves the relayed session");
        assert_eq!(
            served.lock().await.first().map(String::as_str),
            Some(dialer_peer.as_str())
        );
        serving.abort();
    }

    #[tokio::test]
    async fn a_refusing_relay_is_a_typed_error_and_counts_as_a_close() {
        let broker = start_broker().await;
        let (dialer_identity, listener_identity) = dialer_and_listener();
        let listener_peer = listener_identity.public_hex();

        // No candidates: the punch fails immediately, so the fallback is
        // ordered without spending a candidate slice. This test is about the
        // relay's accounting, not the punch's timing.
        Rendezvous::new(listener_identity, Vec::new(), REGISTRATION_TTL_MS)
            .register(&broker)
            .await
            .expect("the peer registers with no direct candidates");

        // Bind a port and drop it: connecting there is refused, not blackholed.
        let refusing = TcpListener::bind(loopback())
            .await
            .expect("a loopback listener");
        let refusing_address = refusing.local_addr().expect("the bound address");
        drop(refusing);

        let mut dialer = MeshSession::join(
            dialer_identity,
            config(&broker, Some(refusing_address), DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");

        // Each attempt is a fallback that never opened a channel. Jumping the
        // caller's clock past the stable window between attempts is what makes
        // the accounting visible: a relay marked connected before it opened
        // would look stable and reset the retry budget to 1 every time.
        let mut now = now_ms();
        for attempt in 1..=6u8 {
            let error = timeout(PATIENCE, dialer.connect(&listener_peer, now))
                .await
                .unwrap_or_else(|_| panic!("dead-relay connect {attempt} hung"))
                .expect_err("a refusing relay cannot produce a channel");
            assert!(
                matches!(
                    error,
                    SessionError::Relay(RelayError::Io(std::io::ErrorKind::ConnectionRefused))
                ),
                "attempt {attempt}: the refusal must stay typed, got {error:?}"
            );
            assert!(
                matches!(dialer.path(), PathState::Rendezvous | PathState::Closed),
                "attempt {attempt}: a relay that never opened must not remain the path, got {:?}",
                dialer.path()
            );
            now = now.saturating_add(STABLE_WINDOW_MS + 1_000);
        }
        assert_eq!(
            dialer.path(),
            PathState::Closed,
            "six dead-relay attempts must exhaust the budget, not reset it"
        );

        let exhausted = timeout(PATIENCE, dialer.connect(&listener_peer, now))
            .await
            .expect("the exhausted connect hung")
            .expect_err("an exhausted path cannot produce a channel");
        assert!(
            matches!(exhausted, SessionError::Exhausted),
            "expected Exhausted, got {exhausted:?}"
        );
    }

    #[tokio::test]
    async fn a_served_session_meets_a_relayed_connect_without_connecting() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let listener_identity = Identity::generate();
        let listener_peer = listener_identity.public_hex();

        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
        let serve = spawn_serve(&listener, move |peer_id, channel| {
            let seen_tx = seen_tx.clone();
            async move {
                let _ = seen_tx.send(peer_id);
                echo_frames(channel).await;
            }
        });

        // The listener still answers on its bound address, but its published
        // candidate is a UDP socket that reads nothing. The dialer's direct
        // punch must fail and fall back to the relay.
        let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
        let dead_addr = dead.local_addr().expect("the dead address");
        Rendezvous::new(
            listener_identity.clone(),
            vec![Candidate::new(
                CandidateKind::Udp,
                dead_addr.to_string(),
                now_ms(),
            )],
            REGISTRATION_TTL_MS,
        )
        .register(&broker)
        .await
        .expect("the dead candidate is registered");

        let dialer_identity = dialer_for(&listener_identity.public_bytes());
        let dialer_peer = dialer_identity.public_hex();
        let mut dialer = MeshSession::join(
            dialer_identity,
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");

        // The listener never calls `connect`: `serve` must meet the request the
        // dialer left at the broker.
        let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
            .await
            .expect("the served relay connect timed out")
            .expect("the served session meets the dialer on the relay");

        assert!(!channel.is_direct(), "there is no live direct candidate");
        assert_eq!(dialer.path(), PathState::Relayed);
        assert_eq!(channel.peer(), listener_identity.public_bytes());

        let seen = timeout(PATIENCE, seen_rx.recv())
            .await
            .expect("the relay handler was never called")
            .expect("the handler reports the dialer");
        assert_eq!(seen, dialer_peer);

        echo_once(&mut channel, 51).await;
        serve.abort();
        drop(dead);
    }

    #[tokio::test]
    async fn a_served_session_serves_two_relayed_connects_in_a_row() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let listener_identity = Identity::generate();
        let listener_peer = listener_identity.public_hex();
        let listener_key = listener_identity.public_bytes();

        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
        let serve = spawn_serve(&listener, move |peer_id, channel| {
            let seen_tx = seen_tx.clone();
            async move {
                let _ = seen_tx.send(peer_id);
                echo_frames(channel).await;
            }
        });

        let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
        let dead_addr = dead.local_addr().expect("the dead address");
        Rendezvous::new(
            listener_identity,
            vec![Candidate::new(
                CandidateKind::Udp,
                dead_addr.to_string(),
                now_ms(),
            )],
            REGISTRATION_TTL_MS,
        )
        .register(&broker)
        .await
        .expect("the dead candidate is registered");

        for id in [61, 62] {
            let dialer_identity = dialer_for(&listener_key);
            let dialer_peer = dialer_identity.public_hex();
            let mut dialer = MeshSession::join(
                dialer_identity,
                config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
            )
            .await
            .expect("the dialer joins");

            let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
                .await
                .unwrap_or_else(|_| panic!("the relay connect {id} timed out"))
                .unwrap_or_else(|error| panic!("the relay connect {id} failed: {error}"));
            assert!(!channel.is_direct());
            echo_once(&mut channel, id).await;
            assert_eq!(
                timeout(PATIENCE, seen_rx.recv())
                    .await
                    .expect("the relay handler was never called")
                    .as_deref(),
                Some(dialer_peer.as_str()),
                "the serving loop must keep polling after the first relayed peer"
            );
        }

        serve.abort();
        drop(dead);
    }

    #[tokio::test]
    async fn a_refused_relay_request_does_not_stop_the_serve_loop() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let listener_identity = Identity::generate();
        let listener_peer = listener_identity.public_hex();
        let listener_key = listener_identity.public_bytes();

        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
        let serve = spawn_serve(&listener, move |peer_id, channel| {
            let seen_tx = seen_tx.clone();
            async move {
                let _ = seen_tx.send(peer_id);
                echo_frames(channel).await;
            }
        });

        // A request that names this session to itself: `for_peer` can never
        // pair a key with itself, so `serve` must refuse it and keep polling.
        let self_request =
            Rendezvous::new(listener_identity.clone(), Vec::new(), REGISTRATION_TTL_MS)
                .request(&broker, &listener_peer, "self-session", REQUEST_TTL_MS)
                .await
                .expect("the broker accepts a self-addressed request");
        assert_eq!(self_request.requester_id, listener_peer);

        let dead = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
        let dead_addr = dead.local_addr().expect("the dead address");
        Rendezvous::new(
            listener_identity,
            vec![Candidate::new(
                CandidateKind::Udp,
                dead_addr.to_string(),
                now_ms(),
            )],
            REGISTRATION_TTL_MS,
        )
        .register(&broker)
        .await
        .expect("the dead candidate is registered");

        let dialer_identity = dialer_for(&listener_key);
        let dialer_peer = dialer_identity.public_hex();
        let mut dialer = MeshSession::join(
            dialer_identity,
            config(&broker, Some(relay), FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");
        let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
            .await
            .expect("the connect after a refused request timed out")
            .expect("the real peer is served after a refused request");
        assert!(!channel.is_direct());

        echo_once(&mut channel, 71).await;
        assert_eq!(
            timeout(PATIENCE, seen_rx.recv())
                .await
                .expect("the relay handler was never called")
                .as_deref(),
            Some(dialer_peer.as_str())
        );

        serve.abort();
        drop(dead);
    }

    /// The grammar: a set id is the random legacy base plus the relay it names.
    #[test]
    fn a_suffixed_relay_session_id_round_trips_through_the_grammar() {
        let relay: SocketAddr = "10.0.0.7:9000".parse().expect("an address");
        let id = relay_session_id(relay);
        let (base, parsed) = split_relay_session(&id);
        assert_eq!(base.len(), 32, "the base stays the legacy 32 hex: {id}");
        assert!(base.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(parsed, Some(relay));

        let legacy = "0123456789abcdef0123456789abcdef";
        assert_eq!(split_relay_session(legacy), (legacy, None));
    }

    /// The rollback flag: on by default, off only for the exact value `0`.
    #[test]
    fn the_relay_set_flag_is_on_unless_the_operator_sets_zero() {
        assert!(relay_set_enabled_from(None));
        assert!(relay_set_enabled_from(Some("1")));
        assert!(!relay_set_enabled_from(Some("0")));
    }

    /// A suffix outside the target's configured set is a refusal; a suffix
    /// inside it is that relay; no suffix is the primary.
    #[test]
    fn a_target_refuses_a_relay_it_does_not_configure() {
        let primary: SocketAddr = "127.0.0.1:9000".parse().expect("an address");
        let second: SocketAddr = "127.0.0.1:9001".parse().expect("an address");
        let outside: SocketAddr = "127.0.0.1:9002".parse().expect("an address");
        let base = "0123456789abcdef0123456789abcdef";

        assert_eq!(
            target_relay(&[primary, second], &format!("{base}@{second}")),
            Some(second)
        );
        assert_eq!(
            target_relay(&[primary, second], &format!("{base}@{outside}")),
            None,
            "a target must never dial a relay it does not configure"
        );
    }

    #[test]
    fn a_session_id_without_a_suffix_uses_the_primary() {
        let primary: SocketAddr = "127.0.0.1:9000".parse().expect("an address");
        let second: SocketAddr = "127.0.0.1:9001".parse().expect("an address");
        let legacy = "0123456789abcdef0123456789abcdef";
        assert_eq!(target_relay(&[primary, second], legacy), Some(primary));
        assert_eq!(target_relay(&[], legacy), None);
    }

    /// The first relay that answers a probe is chosen; the second is never
    /// connected.
    #[tokio::test]
    async fn the_first_reachable_relay_is_chosen_without_connecting_the_second() {
        let first = start_relay().await;
        let second_listener = TcpListener::bind(loopback())
            .await
            .expect("a loopback listener");
        let second = second_listener.local_addr().expect("the bound address");
        assert_eq!(choose_relay(&[first, second], 0).await, Some(first));
        assert!(
            timeout(Duration::from_millis(100), second_listener.accept())
                .await
                .is_err(),
            "the second relay must not be probed once the first answered"
        );
    }

    /// A dead first relay is skipped by the probe, so the note that follows
    /// names the second one.
    #[tokio::test]
    async fn an_unreachable_first_relay_falls_to_the_second_before_the_note_is_left() {
        let dead = start_dead_relay().await;
        let live = start_relay().await;
        assert_eq!(choose_relay(&[dead, live], 0).await, Some(live));
    }

    /// A relay that answers the probe but refuses the pairing is left behind:
    /// the cursor advances and the next connect starts from the next relay.
    #[tokio::test]
    async fn a_failed_pairing_rotates_the_next_connect() {
        let broker = start_broker().await;
        let live = start_relay().await;
        // A listener that accepts and immediately closes: the probe succeeds
        // (the TCP connect does), the pairing handshake does not.
        let refusing = TcpListener::bind(loopback())
            .await
            .expect("a loopback listener");
        let refusing_address = refusing.local_addr().expect("the bound address");
        tokio::spawn(async move {
            loop {
                if let Ok((stream, _)) = refusing.accept().await {
                    drop(stream);
                }
            }
        });

        let target = Identity::generate();
        Rendezvous::new(target.clone(), Vec::new(), REGISTRATION_TTL_MS)
            .register(&broker)
            .await
            .expect("the target registers");

        let mut dialer = MeshSession::join(
            Identity::generate(),
            config_with_relays(&broker, vec![refusing_address, live], FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");

        let error = timeout(PATIENCE, dialer.connect(&target.public_hex(), now_ms()))
            .await
            .expect("the dead pairing hung")
            .expect_err("a relay that never pairs cannot open a channel");
        assert!(
            matches!(error, SessionError::Relay(_)),
            "expected a typed relay error, got {error:?}"
        );
        assert_eq!(
            dialer.relay_cursor(),
            1,
            "the pairing failure advances the cursor"
        );
        assert_eq!(dialer.choose_relay().await, Some(live));
    }

    #[tokio::test]
    async fn no_relay_is_still_relay_unavailable() {
        let broker = start_broker().await;
        let target = Identity::generate();
        Rendezvous::new(target.clone(), Vec::new(), REGISTRATION_TTL_MS)
            .register(&broker)
            .await
            .expect("the target registers");
        let mut dialer = MeshSession::join(
            Identity::generate(),
            config(&broker, None, FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");
        let error = timeout(PATIENCE, dialer.connect(&target.public_hex(), now_ms()))
            .await
            .expect("the connect hung")
            .expect_err("no relay cannot produce a channel");
        assert!(
            matches!(error, SessionError::RelayUnavailable),
            "expected RelayUnavailable, got {error:?}"
        );
    }

    /// Two peers with the same relay set meet on the relay the note names,
    /// even when the first configured relay is dead.
    #[tokio::test]
    async fn two_peers_meet_on_the_relay_named_in_the_note() {
        let broker = start_broker().await;
        let dead = start_dead_relay().await;
        let live = start_relay().await;
        let relays = vec![dead, live];
        let listener_identity = Identity::generate();
        let listener_peer = listener_identity.public_hex();

        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config_with_relays(&broker, relays.clone(), FALLBACK_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
        let serve = spawn_serve(&listener, move |peer_id, channel| {
            let seen_tx = seen_tx.clone();
            async move {
                let _ = seen_tx.send(peer_id);
                echo_frames(channel).await;
            }
        });

        // A published candidate nobody answers: the direct punch must fail so
        // the path orders the relay.
        let dead_udp = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
        Rendezvous::new(
            listener_identity.clone(),
            vec![Candidate::new(
                CandidateKind::Udp,
                dead_udp.local_addr().expect("the dead address").to_string(),
                now_ms(),
            )],
            REGISTRATION_TTL_MS,
        )
        .register(&broker)
        .await
        .expect("the dead candidate is registered");

        let dialer_identity = dialer_for(&listener_identity.public_bytes());
        let dialer_peer = dialer_identity.public_hex();
        let mut dialer = MeshSession::join(
            dialer_identity,
            config_with_relays(&broker, relays, FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");

        let mut channel = timeout(PATIENCE, dialer.connect(&listener_peer, now_ms()))
            .await
            .expect("the relay connect timed out")
            .expect("the pair meets on the relay named in the note");
        assert!(!channel.is_direct(), "there is no live direct candidate");
        assert_eq!(dialer.path(), PathState::Relayed);

        let seen = timeout(PATIENCE, seen_rx.recv())
            .await
            .expect("the relay handler was never called")
            .expect("the handler reports the dialer");
        assert_eq!(seen, dialer_peer);
        echo_once(&mut channel, 52).await;
        serve.abort();
        drop(dead_udp);
    }

    #[tokio::test]
    async fn a_revoked_requester_note_takes_no_slot() {
        // The same relayed pair as above, with a caller filter that refuses everyone: the note is
        // asked about at intake and dropped before it can take a serve slot or reach the handler.
        let broker = start_broker().await;
        let dead = start_dead_relay().await;
        let live = start_relay().await;
        let relays = vec![dead, live];
        let listener_identity = Identity::generate();
        let listener_peer = listener_identity.public_hex();
        let listener = Arc::new(
            MeshSession::join(
                listener_identity.clone(),
                config_with_relays(&broker, relays.clone(), FALLBACK_TIMEOUT_MS),
            )
            .await
            .expect("the listener joins"),
        );
        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&asked);
        let filter: PeerFilter = Arc::new(move |_peer: &str| {
            counter.fetch_add(1, Ordering::SeqCst);
            false
        });
        let serve = {
            let listener = Arc::clone(&listener);
            tokio::spawn(async move {
                listener
                    .serve_with_filter(HANDSHAKE_TIMEOUT, filter, move |peer_id, channel| {
                        let seen_tx = seen_tx.clone();
                        async move {
                            let _ = seen_tx.send(peer_id);
                            echo_frames(channel).await;
                        }
                    })
                    .await
            })
        };

        // A published candidate nobody answers: the direct punch must fail so the path orders
        // the relay and the note is what the poller reads.
        let dead_udp = UdpSocket::bind(loopback()).await.expect("a dead UDP port");
        Rendezvous::new(
            listener_identity.clone(),
            vec![Candidate::new(
                CandidateKind::Udp,
                dead_udp.local_addr().expect("the dead address").to_string(),
                now_ms(),
            )],
            REGISTRATION_TTL_MS,
        )
        .register(&broker)
        .await
        .expect("the dead candidate is registered");

        let dialer_identity = dialer_for(&listener_identity.public_bytes());
        let mut dialer = MeshSession::join(
            dialer_identity,
            config_with_relays(&broker, relays, FALLBACK_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");
        // The filtered note never pairs, so the dialer's connect does not succeed; the timeout
        // is the test's bound, not the session's patience.
        let _pending = timeout(
            Duration::from_secs(3),
            dialer.connect(&listener_peer, now_ms()),
        )
        .await;
        assert!(
            asked.load(Ordering::SeqCst) >= 1,
            "the filter was asked at note intake"
        );
        assert!(
            seen_rx.try_recv().is_err(),
            "the handler never ran for a refused requester"
        );
        serve.abort();
        drop(dead_udp);
    }

    #[tokio::test]
    async fn a_broker_that_never_answers_is_a_typed_timeout_at_the_configured_bound() {
        let broker = start_stalling_broker().await;
        let peer = Identity::generate().public_hex();
        let lookup_timeout_ms = 150;

        let mut dialer = MeshSession::join(
            Identity::generate(),
            MeshConfig {
                brokers: vec![BrokerEndpoint::parse(&broker).expect("a broker endpoint")],
                relays: Vec::new(),
                bind: loopback(),
                stun_server: None,
                punch_timeout_ms: 5_000,
                lookup_timeout_ms,
                broker_trust: BrokerTrust::default(),
            },
        )
        .await
        .expect("the stalling broker answers a registration");

        let started = Instant::now();
        let error = timeout(PATIENCE, dialer.connect(&peer, now_ms()))
            .await
            .expect("a broker that never answers must not hang a connect")
            .expect_err("a broker that never answers has no candidates");
        let elapsed = started.elapsed();

        assert!(
            matches!(error, SessionError::Rendezvous(RendezvousError::Timeout)),
            "expected a typed rendezvous timeout, got {error:?}"
        );
        assert!(
            elapsed >= Duration::from_millis(lookup_timeout_ms),
            "the lookup timed out before its configured bound: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "the lookup must use its configured {lookup_timeout_ms} ms bound, \
             not the 5 s path deadline: {elapsed:?}"
        );
        assert_eq!(
            dialer.path(),
            PathState::Rendezvous,
            "a transport timeout must not tick the path past a deadline it never reached"
        );
    }

    #[tokio::test]
    async fn an_expired_registration_is_a_typed_error_not_a_hang() {
        let broker = start_broker().await;
        let (dialer_identity, expired_identity) = dialer_and_listener();
        let expired = expired_identity.public_hex();

        let mut dialer =
            MeshSession::join(dialer_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
                .await
                .expect("the dialer joins");
        // A one-millisecond ttl and a minute between refreshes: by the time the
        // dialer looks, the broker's answer is a 404.
        let _expired = MeshSession::join_with_ttl(
            expired_identity,
            config(&broker, None, DIRECT_TIMEOUT_MS),
            1,
            60_000,
        )
        .await
        .expect("the expired session joins");
        tokio::time::sleep(Duration::from_millis(20)).await;

        let error = timeout(PATIENCE, dialer.connect(&expired, now_ms()))
            .await
            .expect("connect must not hang when the lookup is a 404")
            .expect_err("an expired registration is not a peer");

        match error {
            SessionError::UnknownPeer(peer) => assert_eq!(peer, expired),
            other => panic!("expected UnknownPeer, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_joined_session_keeps_its_registration_fresh() {
        let broker = start_broker().await;
        let listener_identity = Identity::generate();
        let listener_peer = listener_identity.public_hex();

        let _listener = MeshSession::join_with_ttl(
            listener_identity,
            config(&broker, None, DIRECT_TIMEOUT_MS),
            200,
            50,
        )
        .await
        .expect("the listener joins");

        // Past the 200 ms ttl by 150 ms. Without the refresh task the broker
        // would answer 404; with it, the last re-signing is at most one
        // refresh period old.
        tokio::time::sleep(Duration::from_millis(350)).await;

        // Poll instead of a one-shot lookup (L3021): under full-workspace
        // parallel load the 50 ms refresh tick can be starved past the
        // 200 ms ttl, so a single lookup can land in the gap and answer 404
        // even though the refresh task is alive (the L2832 flake). The
        // refresh re-registers on every tick, so a live task republishes
        // within a tick or two and the poll sees it; a dead one never
        // republishes and the deadline below still fails the test. The
        // 350 ms sleep stays load-bearing: it puts us past the initial
        // registration's ttl, so an early Ok cannot be that registration.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let lookup = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
                .lookup(&broker, &listener_peer)
                .await;
            if lookup.is_ok() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the refresh task must keep the registration findable: {lookup:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    // ---- C2-1: endpoint sets ----------------------------------------------------------------

    /// A legacy config names one broker and at most one relay; the set is that
    /// list of one, and the display helpers agree.
    #[test]
    fn a_legacy_single_broker_is_the_one_element_set() {
        let single = config("http://127.0.0.1:8080", None, DIRECT_TIMEOUT_MS);
        assert_eq!(single.brokers.len(), 1);
        assert_eq!(single.primary_broker().authority(), "127.0.0.1:8080");
        assert_eq!(single.primary_relay(), None);

        let relay: SocketAddr = "127.0.0.1:9000".parse().expect("an address");
        let with_relay = config("http://127.0.0.1:8080", Some(relay), DIRECT_TIMEOUT_MS);
        assert_eq!(with_relay.primary_relay(), Some(relay));
    }

    #[test]
    fn an_empty_broker_set_is_refused_at_startup() {
        let config = MeshConfig {
            brokers: Vec::new(),
            relays: Vec::new(),
            bind: loopback(),
            stun_server: None,
            punch_timeout_ms: DIRECT_TIMEOUT_MS,
            lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
            broker_trust: BrokerTrust::default(),
        };
        let error = config.validate().expect_err("a mesh needs a broker");
        assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
    }

    #[test]
    fn a_duplicate_broker_in_the_session_set_is_refused() {
        let endpoint = BrokerEndpoint::parse("http://127.0.0.1:8080").expect("a loopback endpoint");
        let config = MeshConfig {
            brokers: vec![endpoint.clone(), endpoint],
            relays: Vec::new(),
            bind: loopback(),
            stun_server: None,
            punch_timeout_ms: DIRECT_TIMEOUT_MS,
            lookup_timeout_ms: LOOKUP_TIMEOUT_MS,
            broker_trust: BrokerTrust::default(),
        };
        let error = config
            .validate()
            .expect_err("the same broker twice is a mistake");
        assert!(matches!(error, RendezvousError::BadUrl(_)), "{error}");
    }

    #[test]
    fn the_debug_shape_carries_no_seed() {
        let pin = "ab".repeat(32);
        let endpoint = BrokerEndpoint::parse(&format!("https://127.0.0.1:8443#pin={pin}"))
            .expect("a pinned endpoint");
        let debug = format!("{endpoint:?}");
        assert!(
            debug.contains("pin"),
            "the pin is config, and it is shown: {debug}"
        );
        assert!(
            !debug.to_ascii_lowercase().contains("seed")
                && !debug.to_ascii_lowercase().contains("private"),
            "a debug shape never carries key material: {debug}"
        );
    }

    // ---- C2-3: broker failover ---------------------------------------------------------------

    /// An address nothing listens on: bind a port, note it, drop the listener.
    async fn a_dead_broker() -> String {
        let listener = TcpListener::bind(loopback())
            .await
            .expect("a loopback listener");
        let address = listener.local_addr().expect("the bound address");
        drop(listener);
        format!("http://{address}")
    }

    fn config_set(
        brokers: &[&str],
        relay: Option<SocketAddr>,
        punch_timeout_ms: u64,
    ) -> MeshConfig {
        config_set_with_lookup(brokers, relay, punch_timeout_ms, LOOKUP_TIMEOUT_MS)
    }

    fn config_set_with_lookup(
        brokers: &[&str],
        relay: Option<SocketAddr>,
        punch_timeout_ms: u64,
        lookup_timeout_ms: u64,
    ) -> MeshConfig {
        MeshConfig {
            brokers: brokers
                .iter()
                .map(|broker| BrokerEndpoint::parse(broker).expect("a broker endpoint"))
                .collect(),
            relays: relay.into_iter().collect(),
            bind: loopback(),
            stun_server: None,
            punch_timeout_ms,
            lookup_timeout_ms,
            broker_trust: BrokerTrust::default(),
        }
    }

    /// Register `identity` with `addresses` at `broker`, as a peer that moved
    /// would.
    async fn publish_at(broker: &str, identity: &Identity, addresses: &[&str]) {
        let candidates = addresses
            .iter()
            .map(|address| Candidate::new(CandidateKind::Udp, *address, now_ms()))
            .collect();
        Rendezvous::new(identity.clone(), candidates, REGISTRATION_TTL_MS)
            .register(broker)
            .await
            .expect("the peer registers");
    }

    #[tokio::test]
    async fn a_peer_is_registered_at_every_broker() {
        let first = start_broker().await;
        let second = start_broker().await;
        let identity = Identity::generate();
        let peer = identity.public_hex();

        let _session = MeshSession::join(
            identity,
            config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the session joins both brokers");

        for broker in [&first, &second] {
            let lookup = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
                .lookup(broker, &peer)
                .await;
            assert!(
                lookup.is_ok(),
                "the peer must be registered at every broker ({broker}): {lookup:?}"
            );
        }
    }

    #[tokio::test]
    async fn one_dead_broker_does_not_fail_the_join() {
        let live = start_broker().await;
        let dead = a_dead_broker().await;

        let session = MeshSession::join(
            Identity::generate(),
            config_set(&[&live, &dead], None, DIRECT_TIMEOUT_MS),
        )
        .await;
        assert!(
            session.is_ok(),
            "one dead broker must not fail the join: {:?}",
            session.err()
        );
    }

    #[tokio::test]
    async fn every_broker_dead_fails_the_join_with_a_typed_error() {
        let first = a_dead_broker().await;
        let second = a_dead_broker().await;

        let error = MeshSession::join(
            Identity::generate(),
            config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect_err("no broker can take the registration");
        assert!(
            matches!(error, SessionError::Rendezvous(_)),
            "expected a typed rendezvous error, got {error:?}"
        );
    }

    #[tokio::test]
    async fn a_lookup_unions_and_dedupes_candidates_from_every_broker() {
        let first = start_broker().await;
        let second = start_broker().await;
        let dialer = MeshSession::join(
            Identity::generate(),
            config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");
        let peer_identity = Identity::generate();
        let peer = peer_identity.public_hex();
        let a = "127.0.0.1:41001";
        let b = "127.0.0.1:41002";
        let c = "127.0.0.1:41003";
        publish_at(&first, &peer_identity, &[a, b]).await;
        publish_at(&second, &peer_identity, &[b, c]).await;

        let now = now_ms();
        let found = dialer
            .lookup(&peer, now + 5_000, now)
            .await
            .expect("each broker has an answer");
        let Lookup::Candidates(addresses) = found else {
            panic!("a registered peer has candidates");
        };
        let expected: Vec<SocketAddr> = [a, b, c]
            .iter()
            .map(|address| address.parse().expect("an address"))
            .collect();
        assert_eq!(
            addresses, expected,
            "the union is deduped and the primary broker's order comes first"
        );
    }

    #[tokio::test]
    async fn a_hit_at_one_broker_beats_an_unknown_at_another() {
        let first = start_broker().await;
        let second = start_broker().await;
        let dialer = MeshSession::join(
            Identity::generate(),
            config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");
        let peer_identity = Identity::generate();
        let peer = peer_identity.public_hex();
        publish_at(&second, &peer_identity, &["127.0.0.1:42001"]).await;

        let now = now_ms();
        let found = dialer
            .lookup(&peer, now + 5_000, now)
            .await
            .expect("the second broker knows the peer");
        let Lookup::Candidates(addresses) = found else {
            panic!("a registered peer has candidates");
        };
        assert_eq!(
            addresses,
            vec!["127.0.0.1:42001".parse().expect("an address")]
        );
    }

    #[tokio::test]
    async fn an_unknown_everywhere_is_unknown_peer() {
        let first = start_broker().await;
        let second = start_broker().await;
        let dialer = MeshSession::join(
            Identity::generate(),
            config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");
        let peer = Identity::generate().public_hex();

        let now = now_ms();
        let error = dialer
            .lookup(&peer, now + 5_000, now)
            .await
            .expect_err("no broker knows the peer");
        assert!(
            matches!(&error, SessionError::UnknownPeer(unknown) if unknown == &peer),
            "expected UnknownPeer, got {error:?}"
        );
    }

    #[tokio::test]
    async fn a_hung_broker_does_not_eat_the_whole_punch_deadline() {
        let live = start_broker().await;
        let hung = start_stalling_broker().await;
        let dialer = MeshSession::join(
            Identity::generate(),
            config_set_with_lookup(&[&live, &hung], None, 5_000, 150),
        )
        .await
        .expect("the stalling broker takes a registration");
        let peer_identity = Identity::generate();
        let peer = peer_identity.public_hex();
        publish_at(&live, &peer_identity, &["127.0.0.1:43001"]).await;

        let now = now_ms();
        let started = Instant::now();
        let found = dialer
            .lookup(&peer, now + 5_000, now)
            .await
            .expect("the live broker answers");
        let elapsed = started.elapsed();
        assert!(matches!(found, Lookup::Candidates(_)));
        assert!(
            elapsed < Duration::from_secs(2),
            "a hung broker must not spend the 5 s punch deadline: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn a_path_deadline_is_preserved_with_two_hung_brokers() {
        let first = start_stalling_broker().await;
        let second = start_stalling_broker().await;
        let dialer = MeshSession::join(
            Identity::generate(),
            config_set_with_lookup(&[&first, &second], None, 300, 5_000),
        )
        .await
        .expect("the stalling brokers take a registration");
        let peer = Identity::generate().public_hex();

        let now = now_ms();
        let started = Instant::now();
        let result = dialer.lookup(&peer, now + 300, now).await;
        let elapsed = started.elapsed();
        assert!(
            matches!(result, Ok(Lookup::TimedOut)),
            "the path deadline is a TimedOut tick, not a transport error: {result:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "the lookup must honour the path's deadline: {elapsed:?}"
        );
    }

    #[test]
    fn a_failed_endpoint_is_skipped_until_its_backoff_expires() {
        let brokers = BrokerSet::new(vec![
            BrokerEndpoint::parse("http://127.0.0.1:8081").expect("an endpoint"),
            BrokerEndpoint::parse("http://127.0.0.1:8082").expect("an endpoint"),
        ]);
        let now = 1_000_000;
        assert_eq!(brokers.attempt_order(now), vec![0, 1]);

        brokers.record_failure(0, now);
        assert_eq!(
            brokers.attempt_order(now),
            vec![1],
            "a failed endpoint is skipped while its backoff runs"
        );
        assert_eq!(brokers.attempt_order(now + 999), vec![1]);
        assert_eq!(
            brokers.attempt_order(now + 1_000),
            vec![0, 1],
            "the first backoff is one second"
        );

        // The second consecutive failure doubles the wait, measured from its
        // own instant.
        brokers.record_failure(0, now + 1_000);
        assert_eq!(brokers.attempt_order(now + 2_999), vec![1]);
        assert_eq!(brokers.attempt_order(now + 3_000), vec![0, 1]);

        // The cap: a long outage never backs off past thirty seconds.
        for _ in 0..10 {
            brokers.record_failure(1, now);
        }
        assert_eq!(brokers.attempt_order(now + 29_999), vec![0]);
        assert_eq!(
            brokers.attempt_order(now + 30_000),
            vec![0, 1],
            "the backoff is capped at thirty seconds"
        );
    }

    #[test]
    fn a_recovered_endpoint_is_used_again() {
        let brokers = BrokerSet::new(vec![
            BrokerEndpoint::parse("http://127.0.0.1:8081").expect("an endpoint"),
            BrokerEndpoint::parse("http://127.0.0.1:8082").expect("an endpoint"),
        ]);
        let now = 1_000_000;
        brokers.record_failure(0, now);
        assert_eq!(brokers.attempt_order(now), vec![1]);

        brokers.record_success(0);
        assert_eq!(
            brokers.attempt_order(now),
            vec![0, 1],
            "a success resets the endpoint's health"
        );
    }

    #[tokio::test]
    async fn a_connect_request_is_left_at_every_reachable_broker() {
        let first = start_broker().await;
        let second = start_broker().await;
        let target_identity = Identity::generate();
        let target = target_identity.public_hex();
        for broker in [&first, &second] {
            Rendezvous::new(target_identity.clone(), Vec::new(), REGISTRATION_TTL_MS)
                .register(broker)
                .await
                .expect("the target is registered");
        }
        let dialer = MeshSession::join(
            Identity::generate(),
            config_set(&[&first, &second], None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");

        let note = dialer
            .leave_request_everywhere(&target, "the-session")
            .await
            .expect("both brokers take the note");

        for broker in [&first, &second] {
            let polled = Rendezvous::new(target_identity.clone(), Vec::new(), REGISTRATION_TTL_MS)
                .requests(broker, &target)
                .await
                .expect("the target polls its inbox");
            assert_eq!(polled.len(), 1, "one note at {broker}");
            assert_eq!(polled[0].session_id, note.session_id);
            assert_eq!(
                polled[0].sig, note.sig,
                "the same signed note at every broker, not a re-signed one"
            );
        }
    }

    #[test]
    fn a_note_seen_twice_is_met_once() {
        let requester = Identity::generate();
        let target = Identity::generate().public_hex();
        let now = 1_000_000;
        let note = ConnectRequest::sign(
            &requester,
            target.clone(),
            "session-one",
            now,
            REQUEST_TTL_MS,
        );
        let mut dedupe = NoteDedupe::new();
        assert!(dedupe.admit(&note, now), "the first copy is met");
        assert!(
            !dedupe.admit(&note, now + 1),
            "the same note carried by a second broker is not met twice"
        );
        let other = ConnectRequest::sign(
            &requester,
            target.clone(),
            "session-two",
            now,
            REQUEST_TTL_MS,
        );
        assert!(
            dedupe.admit(&other, now + 2),
            "a different session is a different note"
        );

        // Bounded: the 257th distinct note evicts the oldest.
        for index in 0..NOTE_DEDUPE_CAP {
            let note = ConnectRequest::sign(
                &requester,
                target.clone(),
                format!("filler-{index}"),
                now,
                REQUEST_TTL_MS,
            );
            assert!(dedupe.admit(&note, now + 10));
        }
        assert!(
            dedupe.admit(&note, now + 11),
            "the oldest key was evicted, not remembered forever"
        );

        // Expired: two request ttls after it was seen, an entry is gone.
        let mut dedupe = NoteDedupe::new();
        assert!(dedupe.admit(&note, now));
        assert!(
            dedupe.admit(&note, now + 2 * REQUEST_TTL_MS),
            "an entry older than two request ttls is forgotten"
        );
    }

    #[tokio::test]
    async fn the_poll_merges_two_brokers_inboxes_in_one_tick() {
        let first = start_broker().await;
        let second = start_broker().await;
        let target_identity = Identity::generate();
        let target = target_identity.public_hex();
        for broker in [&first, &second] {
            Rendezvous::new(target_identity.clone(), Vec::new(), REGISTRATION_TTL_MS)
                .register(broker)
                .await
                .expect("the target is registered");
        }
        let requester = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS);
        requester
            .request(&first, &target, "session-a", REQUEST_TTL_MS)
            .await
            .expect("the first note is left");
        requester
            .request(&second, &target, "session-b", REQUEST_TTL_MS)
            .await
            .expect("the second note is left");

        let brokers = BrokerSet::new(vec![
            BrokerEndpoint::parse(&first).expect("an endpoint"),
            BrokerEndpoint::parse(&second).expect("an endpoint"),
        ]);
        let polled = poll_requests(
            &Rendezvous::new(target_identity, Vec::new(), REGISTRATION_TTL_MS),
            &brokers,
            &target,
        )
        .await;
        let mut sessions: Vec<&str> = polled
            .iter()
            .map(|request| request.session_id.as_str())
            .collect();
        sessions.sort_unstable();
        assert_eq!(
            sessions,
            vec!["session-a", "session-b"],
            "one tick drains every broker's inbox"
        );
    }

    #[tokio::test]
    async fn a_refresh_failure_at_one_endpoint_does_not_stop_the_others() {
        let live = start_broker().await;
        let dead = a_dead_broker().await;
        let identity = Identity::generate();
        let peer = identity.public_hex();

        let _session = MeshSession::join_with_ttl(
            identity,
            config_set(&[&live, &dead], None, DIRECT_TIMEOUT_MS),
            200,
            50,
        )
        .await
        .expect("the join succeeds on the live broker");
        // Past the 200 ms ttl by 150 ms: only the live endpoint's refreshes keep
        // the registration findable.
        tokio::time::sleep(Duration::from_millis(350)).await;

        // Poll as in a_joined_session_keeps_its_registration_fresh (L3021):
        // a starved refresh tick can let the 200 ms ttl lapse momentarily
        // under load, and a one-shot lookup in that gap flakes even though
        // the live endpoint's refresh is running. The deadline keeps the
        // failure mode: if the dead endpoint stopped the refresh at the
        // live one, the registration never becomes findable again.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let lookup = Rendezvous::new(Identity::generate(), Vec::new(), REGISTRATION_TTL_MS)
                .lookup(&live, &peer)
                .await;
            if lookup.is_ok() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "one failing endpoint must not stop the refresh at the others: {lookup:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[test]
    fn the_endpoint_log_is_bounded() {
        let logged = (1..=1_000u32)
            .filter(|failures| should_log_failure(*failures))
            .count();
        assert!(
            logged <= 11,
            "a thousand failures must not produce a thousand lines: {logged}"
        );
        assert!(
            logged >= 10,
            "the first failure and each doubling is still reported: {logged}"
        );
    }

    #[tokio::test]
    async fn a_single_broker_session_keeps_the_legacy_behaviour() {
        let broker = start_broker().await;
        let listener_identity = Identity::generate();
        let listener_peer = listener_identity.public_hex();
        let _listener =
            MeshSession::join(listener_identity, config(&broker, None, DIRECT_TIMEOUT_MS))
                .await
                .expect("the listener joins");
        let dialer = MeshSession::join(
            Identity::generate(),
            config(&broker, None, DIRECT_TIMEOUT_MS),
        )
        .await
        .expect("the dialer joins");

        let now = now_ms();
        let found = dialer
            .lookup(&listener_peer, now + 5_000, now)
            .await
            .expect("one broker answers as it always did");
        assert!(
            matches!(found, Lookup::Candidates(_)),
            "a one-element set keeps today's answer"
        );
    }
}
