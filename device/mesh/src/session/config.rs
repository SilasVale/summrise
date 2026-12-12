//! The configuration and error vocabulary of a mesh session.
//!
//! [`MeshConfig`] is what a session needs to join a mesh, and [`SessionError`] is
//! why a join or a connect failed. They are split out of [`super`] so the session
//! driver reads as behaviour; the parent module re-exports every name here, so
//! `crate::session::MeshConfig` and `crate::session::SessionError` keep their paths.

use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

use summrise_core::mesh::PathState;

use crate::endpoint::EndpointError;
use crate::frame::FrameError;
use crate::relay::RelayError;
use crate::relay_tls::RelayTlsError;
use crate::rendezvous::{self, BrokerEndpoint, BrokerTrust, RendezvousError};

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
