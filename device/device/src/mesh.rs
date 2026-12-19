//! The mesh link: this device as a peer, serving the MCP surface it already serves.
//!
//! The design's target is a direct peer path (§5.2): a device joins the mesh, publishes where it
//! can be reached, and a peer that reaches it sends the **same frame the console sends** —
//! `{"id","mcp":{...},"grant":{...}}`. The grant is verified offline by [`crate::remote::admit`],
//! against the same pinned console key, the same device id and the same tool scope the console
//! channel uses; only then does the request reach the MCP handler as [`Caller::Granted`], which is
//! the same authorization path the loopback surface and the console channel take. The answer is
//! `{"id","result"|"error"}`, exactly as on the console channel.
//!
//! **The device id a grant must name is the peer id** — the hex public key in
//! [`crate::identity`]'s file. One key is this device's name on both paths, so a console that
//! registered this device's key issues grants that the mesh accepts without a second registry.
//!
//! **Absent flags mean nothing changes.** Without `--mesh-broker` this module is never started and
//! the device is exactly what it was before the mesh existed. With a broker it joins, registers its
//! candidates and serves; the relay is the floor, so `--mesh-relay` alone (a floor nothing can lead
//! to) and `--mesh-stun` alone (a reflection with nowhere to publish it) are configuration errors
//! rather than silent half-features.
//!
//! **The direct path.** Without a reflector the endpoint binds loopback, so the published candidate
//! is only reachable on this machine and a peer elsewhere uses the relay floor. With
//! `--mesh-stun` the join asks the reflector on the very socket QUIC will own; the endpoint binds
//! the wildcard, and the reflected address is the published candidate (the wildcard itself is never
//! published). A reflector that does not answer is one log line: the join falls back to the local
//! address the kernel would use to reach the reflector, or publishes nothing and leaves the relay
//! as the floor.
//!
//! **The caller side.** A serving session is split on join: `MeshSession::serve_half` is taken
//! first, then the session itself moves into a [`summrise_mesh::DialHandle`] published into the
//! shared [`DialSlot`], so this device can also dial out on the same session (the entry target
//! path reads the slot). The one-shot route dial ([`Dialer`]) keeps its own second session with
//! the same identity and consumes a signed [`RouteGrantEnvelope`]: the grant names the peer to
//! dial, and the channel's authenticated key must be that peer before a frame is sent. The caller
//! decides nothing: it writes one ingress/routing row and the target's own admission pass makes
//! the authorization decision. S5 P4 retired the `SUMMRISE_P5_DIAL`/`SUMMRISE_P5_MESH` gates: the
//! dial and the served route binding are unconditional (rollback is the previous signed release).

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::Value;
use tokio::task::JoinHandle;

use summrise_core::mesh::backoff;
use summrise_mesh::keys::hex_decode;
use summrise_mesh::{
    parse_relay_list, BrokerEndpoint, BrokerTrust, Channel, DialHandle, Frame, Identity, Kind,
    MeshConfig, MeshSession, ServeHalf, SessionError,
};
use summrise_protocol::route::{
    CandidateKind as RouteCandidateKind, RouteError, RouteGrantEnvelope,
};

use crate::config::{Config, MESH_BROKER_PIN_FLAG, MESH_BROKER_PIN_NEXT_FLAG};
use crate::identity;
use crate::mcp::{Arrival, DeviceServer};
use crate::remote::{self, RemoteFrame, RouteDoor};

pub(crate) mod read;
pub(crate) mod stream;

mod answer;
mod dial_slot;
mod group_bridge;

pub(crate) use answer::*;
pub(crate) use dial_slot::*;
pub(crate) use group_bridge::*;

/// How long one authenticated QUIC handshake may take before the connection is closed.
///
/// It covers the whole authentication — the handshake, the challenge this side issues, the hello it
/// reads back and the challenge and signature checks — the same window the console channel uses for
/// a connection it must not let hold the accept loop.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// The one timeout `Path` uses for both the rendezvous wait and the punch.
const PUNCH_TIMEOUT_MS: u64 = 5_000;

/// The default answer wait for one dialed call.
///
/// The console channel's reply budget is the same order (30 s): a dial is one request and one
/// answer, and a peer that cannot answer in this window is a typed timeout, never a blind retry.
/// The MCP forward path does not rely on this default: it passes the per-call wait derived from
/// the request's own budget ([`crate::entry::mcp::forward::dial_wait`]) so a long `runs.*` call is
/// not cut at 30 s. Other callers (the entry's internal reads, console-style dials) keep it.
const DIAL_ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

/// The local UDP address the QUIC endpoint binds when no STUN reflector is configured.
///
/// Loopback, like the HTTP surface, and for the same reason: a device that listens on every
/// interface is one anybody on the network can probe. Without a reflector the candidate a session
/// publishes is its bound address, so this is the loopback deployment; a peer on another machine
/// is reached through the relay floor.
const MESH_BIND: &str = "127.0.0.1:0";

/// The local UDP address the QUIC endpoint binds when a STUN reflector is configured.
///
/// A loopback-bound socket's reflection is `127.0.0.1:<port>`, which no peer on another machine
/// can use. Naming a reflector is therefore the operator's opt-in to a wildcard UDP bind: the
/// exchange can then learn the address the device is seen at from outside. The QUIC handshake
/// still pins every peer by certificate and signed hello, so the wider bind changes reachability,
/// not authorization.
const MESH_STUN_BIND: &str = "0.0.0.0:0";

/// Everything the mesh link needs that the command line does not carry.
#[derive(Clone)]
pub(crate) struct MeshLink {
    /// The rendezvous brokers, in preference order.
    brokers: Vec<BrokerEndpoint>,
    /// The relay floors, in preference order.
    relays: Vec<SocketAddr>,
    /// The STUN reflector the join asks on its own QUIC socket, when configured.
    stun_server: Option<SocketAddr>,
    /// This device's keypair: its peer id, and the id a console grant must name.
    identity: Identity,
    /// The local UDP address the QUIC endpoint binds.
    bind: SocketAddr,
    /// The punch/rendezvous budget `Path` uses, in milliseconds.
    punch_timeout_ms: u64,
    /// How long one broker exchange may take, in milliseconds.
    lookup_timeout_ms: u64,
    /// What this device trusts about the broker: its pins and the insecure opt-in.
    trust: BrokerTrust,
    /// The data directory. A dial happens outside any MCP dispatch, so it writes its one
    /// ingress/routing row to the same append-only audit log through a second [`crate::mcp::Audit`]
    /// handle - the same thing the HTTP surface already does.
    data: PathBuf,
}

impl std::fmt::Debug for MeshLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MeshLink")
            .field("peer_id", &self.identity.public_hex())
            .field("brokers", &self.brokers)
            .field("pinned", &!self.trust.pins().is_empty())
            .field("relays", &self.relays)
            .field("stun_server", &self.stun_server)
            .field("bind", &self.bind)
            .finish_non_exhaustive()
    }
}

/// Why the mesh link could not be built, joined or served.
#[derive(Debug)]
pub(crate) enum MeshError {
    /// `--mesh-broker` is not an origin the rendezvous can dial with the configured trust.
    BadBroker {
        /// The value as the operator wrote it.
        broker: String,
        /// Why it cannot be used, in the rendezvous's own words.
        detail: String,
    },
    /// The broker pin facts cannot make a trust; the flag that named them is the payload.
    BadPin(&'static str),
    /// A broker pin is configured but no broker is: nothing would ever use it.
    PinWithoutBroker,
    /// `--mesh-relay` is not a socket address.
    BadRelay(String),
    /// `--mesh-stun` is not a socket address.
    BadStun(String),
    /// The identity file could not be read or minted.
    Identity(identity::IdentityError),
    /// The session could not be joined, or the endpoint closed underneath it.
    Session(SessionError),
}

impl std::fmt::Display for MeshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MeshError::BadBroker { broker, detail } => {
                write!(
                    f,
                    "the mesh broker {broker:?} is not a usable endpoint: {detail}"
                )
            }
            MeshError::BadPin(flag) => write!(
                f,
                "{flag} is not a usable broker pin: it is 64 hex naming an Ed25519 key, at \
                 most two distinct pins, and a next pin only with a current one"
            ),
            MeshError::PinWithoutBroker => f.write_str(
                "a broker pin is configured but no broker is: nothing would ever use it - \
                 name --mesh-broker as well",
            ),
            MeshError::BadRelay(relay) => write!(
                f,
                "the mesh relay '{relay}' is not an address such as 127.0.0.1:9000"
            ),
            MeshError::BadStun(stun) => write!(
                f,
                "the mesh STUN server '{stun}' is not an address such as 127.0.0.1:3478"
            ),
            MeshError::Identity(error) => write!(f, "{error}"),
            MeshError::Session(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for MeshError {}

impl From<identity::IdentityError> for MeshError {
    fn from(error: identity::IdentityError) -> Self {
        MeshError::Identity(error)
    }
}

impl MeshLink {
    /// Build the link from the configuration, or `None` when no broker flag was given.
    ///
    /// Everything that can be wrong with the configured facts is refused here, at startup, rather
    /// than on the first frame: a broker URL the rendezvous cannot use and an identity file that is
    /// not this device's key are both facts an operator must fix, not conditions to retry.
    pub(crate) fn from_config(config: &Config) -> Result<Option<MeshLink>, MeshError> {
        let trust = broker_trust(config)?;
        let Some(brokers) = config.mesh_broker.as_deref() else {
            if !trust.pins().is_empty() || trust.allows_insecure_plaintext() {
                return Err(MeshError::PinWithoutBroker);
            }
            return Ok(None);
        };
        let brokers =
            summrise_mesh::parse_broker_list_trusted(brokers, &trust).map_err(|error| {
                MeshError::BadBroker {
                    broker: brokers.trim().to_owned(),
                    detail: error.to_string(),
                }
            })?;
        let relays = match config.mesh_relay.as_deref() {
            Some(relays) => parse_relay_list(relays)
                .map_err(|_| MeshError::BadRelay(relays.trim().to_owned()))?,
            None => Vec::new(),
        };
        let stun_server = match config.mesh_stun.as_deref() {
            Some(stun) => Some(
                stun.trim()
                    .parse::<SocketAddr>()
                    .map_err(|_| MeshError::BadStun(stun.trim().to_owned()))?,
            ),
            None => None,
        };
        // The identity is minted or read here, at startup. A device whose key file is unusable must
        // fail loudly: serving a mesh under a name nobody registered is the silent failure this
        // whole module exists to avoid.
        let identity = identity::load_or_mint(&config.data)?;
        let bind: SocketAddr = if stun_server.is_some() {
            MESH_STUN_BIND
        } else {
            MESH_BIND
        }
        .parse()
        .expect("the mesh bind address parses");
        Ok(Some(MeshLink {
            brokers,
            relays,
            stun_server,
            identity,
            bind,
            punch_timeout_ms: PUNCH_TIMEOUT_MS,
            lookup_timeout_ms: summrise_mesh::LOOKUP_TIMEOUT_MS,
            trust,
            data: config.data.clone(),
        }))
    }

    /// This device's peer id: the identity's public key in hex.
    pub(crate) fn peer_id(&self) -> String {
        self.identity.public_hex()
    }

    /// Shorten the rendezvous/punch budget for a test that needs an offline-peer dial to fail
    /// fast (the hub control-broadcast retry tests).
    #[cfg(test)]
    pub(crate) fn set_punch_timeout_for_test(&mut self, ms: u64) {
        self.punch_timeout_ms = ms;
    }

    /// The session configuration this link joins with.
    fn mesh_config(&self) -> MeshConfig {
        MeshConfig {
            brokers: self.brokers.clone(),
            relays: self.relays.clone(),
            bind: self.bind,
            stun_server: self.stun_server,
            punch_timeout_ms: self.punch_timeout_ms,
            lookup_timeout_ms: self.lookup_timeout_ms,
            broker_trust: self.trust.clone(),
        }
    }

    /// Join the mesh as this device: bind the endpoint and publish the candidates.
    pub(crate) async fn join(&self) -> Result<MeshSession, MeshError> {
        MeshSession::join(self.identity.clone(), self.mesh_config())
            .await
            .map_err(MeshError::Session)
    }

    /// Join a client-only session for outbound dials. It binds its own endpoint and can look
    /// peers up and leave relay notes, but publishes no registration: the device's one served
    /// session (`mesh::run`) stays the broker's entry for this peer id. Dialing from a second
    /// registered session would replace that entry with an endpoint no serve loop answers on.
    pub(crate) async fn join_client(&self) -> Result<MeshSession, MeshError> {
        MeshSession::join_client(self.identity.clone(), self.mesh_config())
            .await
            .map_err(MeshError::Session)
    }

    /// The configured brokers as one display line, in preference order.
    fn broker_list(&self) -> String {
        self.brokers
            .iter()
            .map(|broker| broker.origin.to_string())
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// The broker trust the pin facts name, or the typed refusal for a set that cannot be one.
///
/// The pin rules are the mesh crate's ([`BrokerTrust::from_hex`]): 64 hex naming an Ed25519
/// key, at most two distinct pins, and a next pin only with a current one.
pub(crate) fn broker_trust(config: &Config) -> Result<BrokerTrust, MeshError> {
    if config.mesh_broker_pin.is_none() && config.mesh_broker_pin_next.is_some() {
        return Err(MeshError::BadPin(MESH_BROKER_PIN_NEXT_FLAG));
    }
    BrokerTrust::from_hex(
        config.mesh_broker_pin.as_deref(),
        config.mesh_broker_pin_next.as_deref(),
        config.mesh_broker_allow_insecure,
    )
    .map_err(|_| MeshError::BadPin(MESH_BROKER_PIN_FLAG))
}

/// Why a route could not be dialed. Closed set: no variant carries an address, a workspace or a
/// peer id, so a refusal never becomes a directory of who is where.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug)]
pub(crate) enum DialError {
    /// The route value is not a v1 grant this build reads whole.
    Route(RouteError),
    /// The grant's signature is not the pinned console key's.
    BadSignature,
    /// The grant names another caller than this device's own peer id.
    CallerMismatch,
    /// The grant has expired.
    Expired,
    /// The grant names this device as its own target.
    SamePeer,
    /// This one-shot route id was already dialed.
    Reused,
    /// The channel authenticated a peer other than the grant's target.
    TargetMismatch,
    /// The second session could not be joined or the peer could not be reached.
    Session(SessionError),
    /// The peer did not answer within the dial's answer wait (the per-call wait for MCP forwards,
    /// otherwise [`DIAL_ANSWER_TIMEOUT`]).
    Timeout,
    /// The peer answered with something that is not a response frame.
    UnexpectedAnswer,
    /// The target (or this device's own identity) is in the pinned revocation snapshot.
    RevokedPeer,
}

#[cfg_attr(not(test), allow(dead_code))]
impl std::fmt::Display for DialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Route(error) => write!(f, "the route grant is not usable: {error}"),
            Self::BadSignature => f.write_str("the route grant is not signed by the pinned key"),
            Self::CallerMismatch => f.write_str("the route grant names another caller"),
            Self::Expired => f.write_str("the route grant has expired"),
            Self::SamePeer => f.write_str("the route grant names this device as its target"),
            Self::Reused => f.write_str("the route grant was already used"),
            Self::TargetMismatch => {
                f.write_str("the channel authenticated a peer other than the grant's target")
            }
            Self::Session(error) => write!(f, "{error}"),
            Self::Timeout => f.write_str("the dialed peer did not answer in time"),
            Self::UnexpectedAnswer => f.write_str("the dialed peer did not answer with a response"),
            Self::RevokedPeer => f.write_str("the mesh identity is revoked"),
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl std::error::Error for DialError {}

impl From<SessionError> for DialError {
    fn from(error: SessionError) -> Self {
        Self::Session(error)
    }
}

/// One completed dial: who the channel authenticated, how it got there, and the peer's answer.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct Dialed {
    /// The peer the channel authenticated. It is the grant's target: a channel to anyone else is
    /// refused before this value exists.
    pub(crate) peer_id: String,
    /// Whether the path was direct; `false` means the relay floor carried it.
    pub(crate) direct: bool,
    /// The answer frame's payload, today's `{id,result|error}` shape.
    pub(crate) answer: Value,
    /// Milliseconds spent opening the mesh channel (peer lookup and dial), when measured.
    pub(crate) connect_ms: Option<u64>,
    /// Milliseconds spent sending the request frame and waiting for the answer, when measured.
    pub(crate) wait_ms: Option<u64>,
}

/// One opened stream dial (C5a-S3): the split channel to the target that admitted
/// the open. The entry side reads `Kind::Stream` chunks from `recv`; `send` rides
/// along so the source can hold it open for the stream's life (dropping it would
/// half-close the entry→target direction and end the stream at the target). The
/// terminal route writes nothing upstream: frames relay/upstream is retired with
/// the Ops surface (final-architecture 2026-12-15 §1.3).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct DialedStream {
    /// The write half, held open by the source for the stream's life.
    pub(crate) send: summrise_mesh::ChannelSendHalf,
    /// The read half: admitted chunks and the terminal frame arrive here. A
    /// pre-open refusal arrives as a `Kind::Res` error frame instead.
    pub(crate) recv: summrise_mesh::ChannelRecvHalf,
}

/// The P5 caller side of the mesh: a second session with the same identity, used only to dial.
///
/// This dialer holds its own session rather than dialing on the serving one (whose
/// `DialHandle` the shared [`DialSlot`] publishes for entry target forwarding). The session is joined lazily, on the first dial that passes
/// every check, and kept for the next call; the route ids it has used are kept with it, because a
/// route is one-shot.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct Dialer {
    link: MeshLink,
    session: Option<MeshSession>,
    /// The one-shot route ids this dialer has spent, with the moment each grant expires.
    ///
    /// A route is remembered only while it could still be accepted: past its expiry the grant's
    /// own check refuses it first, so the entry is dead weight. That is the bound - one id per
    /// route in flight, not one per route ever dialed, for the process lifetime.
    used: HashMap<String, u64>,
    next_frame: u64,
    /// The device's pinned revocation snapshot: a revoked identity is never dialed.
    revocations: std::sync::Arc<crate::revocations::RevocationPin>,
}

#[cfg_attr(not(test), allow(dead_code))]
/// How many signed route candidates one connect carries. The mesh lookup caps its own candidate
/// list; a signed route is already bounded by the route issuer, this only guards a hostile list.
const MAX_ROUTE_DIAL_CANDIDATES: usize = 16;

/// The signed route's UDP candidates, in the route's order, as socket addresses.
///
/// The mesh connect dials UDP candidates only; a route whose candidates are all TCP or unparseable
/// yields an empty list, and the dialer falls back to a broker lookup.
fn route_dial_candidates(route: &RouteGrantEnvelope) -> Vec<SocketAddr> {
    let mut seen = HashSet::new();
    route
        .route_grant
        .candidates
        .iter()
        .filter(|candidate| candidate.kind == RouteCandidateKind::Udp)
        .filter_map(|candidate| candidate.addr.parse::<SocketAddr>().ok())
        .filter(|address| seen.insert(*address))
        .take(MAX_ROUTE_DIAL_CANDIDATES)
        .collect()
}

impl Dialer {
    /// A dialer over `link`. Nothing is opened until a dial needs it.
    pub(crate) fn new(
        link: MeshLink,
        revocations: std::sync::Arc<crate::revocations::RevocationPin>,
    ) -> Dialer {
        Dialer {
            link,
            session: None,
            used: HashMap::new(),
            next_frame: 1,
            revocations,
        }
    }

    /// Whether the second session has been joined. `false` after a disabled or refused dial.
    #[cfg(test)] // test-only dial seam; no production caller
    pub(crate) fn has_session(&self) -> bool {
        self.session.is_some()
    }

    /// Drop the spent route ids whose grant has expired: they can never pass the expiry check.
    fn forget_expired_routes(&mut self, now_ms: u64) {
        self.used.retain(|_, expires_at_ms| *expires_at_ms > now_ms);
    }

    /// Dial the peer one signed route names, send one call frame and return its answer.
    ///
    /// The checks are facts, in this order: the flag, the grant's version and signature against
    /// `key` (the same pinned console key the callee checks), the caller it names against this
    /// device's peer id, its target against this device's, its expiry, and its one-shot id. Only
    /// then is the ingress row written and the second session opened. The caller makes no
    /// authorization decision: `mcp` runs at the target, under the target's one admission pass.
    #[cfg(test)] // test-only dial seam; production entries use dial_*_for_entry
    pub(crate) async fn dial(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        mcp: Value,
        grant: Option<summrise_core::grant::GrantEnvelope>,
        call: &str,
    ) -> Result<Dialed, DialError> {
        let authority = grant.map(CallAuthority::Grant);
        self.dial_with(
            route,
            key,
            None,
            None,
            mcp,
            authority,
            call,
            true,
            DIAL_ANSWER_TIMEOUT,
        )
        .await
    }

    /// Dial with the portable principal credential a browser entry forwards.
    ///
    /// The route is the same routing fact and the checks are the same; only the authority member
    /// of the frame differs. The credential is forwarded unchanged: the target runs its one
    /// admission pass, its one `authorize` and its one audit pair, exactly as for a grant.
    #[cfg(test)] // test-only dial seam; production entries use dial_principal_for_entry
    pub(crate) async fn dial_principal(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        mcp: Value,
        principal: summrise_protocol::PrincipalCredential,
        call: &str,
    ) -> Result<Dialed, DialError> {
        self.dial_with(
            route,
            key,
            None,
            None,
            mcp,
            Some(CallAuthority::Principal(Box::new(principal))),
            call,
            true,
            DIAL_ANSWER_TIMEOUT,
        )
        .await
    }

    /// Dial with a principal credential from the entry door, which already wrote the one
    /// caller-side ingress row with the browser's call id.
    ///
    /// Otherwise identical to [`Dialer::dial_principal`]: the target still runs its one admission
    /// pass, one `authorize` and one audit pair. The row is written once, by the door that knows
    /// the id the page will correlate with.
    #[allow(clippy::too_many_arguments)] // the grant certificate and the principal certificate are distinct authorities
    pub(crate) async fn dial_principal_for_entry(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        certificate: Option<&summrise_protocol::SubkeyCertificate>,
        principal_certificate: Option<&summrise_protocol::SubkeyCertificate>,
        mcp: Value,
        principal: summrise_protocol::PrincipalCredential,
        call: &str,
    ) -> Result<Dialed, DialError> {
        self.dial_with(
            route,
            key,
            certificate,
            principal_certificate,
            mcp,
            Some(CallAuthority::Principal(Box::new(principal))),
            call,
            false,
            DIAL_ANSWER_TIMEOUT,
        )
        .await
    }

    /// Dial one target with a grant authority from a hub entry door (S4): the caller wrote its one
    /// `entry_route` row, so no ingress row is written here (`ingress = false`), and the frame
    /// carries the shared 32-hex `trace` plus the exact payload the entry budgeted.
    ///
    /// `answer_timeout` is this call's wait for the target's answer: the MCP forward path passes
    /// the request's own budget so a long run is not cut at the 30 s default.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn dial_grant_for_entry(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        route_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        grant: &summrise_protocol::GrantEnvelope,
        grant_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        mcp: Value,
        trace: &str,
        answer_timeout: Duration,
    ) -> Result<Dialed, DialError> {
        let frame_id = crate::entry::mcp::forward::grant_frame_id(&mcp, self.next_frame);
        let issued = crate::entry::mcp::control::IssuedRoute {
            envelope: route.clone(),
            subkey: route_subkey.cloned(),
        };
        let now_ms = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        let deadline_ms = crate::entry::mcp::forward::forward_deadline_ms(&mcp, now_ms).min(
            now_ms.saturating_add(u64::try_from(answer_timeout.as_millis()).unwrap_or(u64::MAX)),
        );
        let payload = crate::entry::mcp::forward::grant_frame_payload(
            &mcp,
            grant,
            grant_subkey,
            &issued,
            trace,
            frame_id,
            Some(deadline_ms),
        )
        .map_err(|_| DialError::UnexpectedAnswer)?;
        self.dial_entry_payload_timed(route, key, frame_id, payload, answer_timeout)
            .await
    }

    /// Dial one target with a principal credential from the hub entry's `/mcp` proxy (S4): the
    /// grant/principal dual of [`Dialer::dial_grant_for_entry`], carrying the shared `trace` and
    /// the entry-budgeted payload, with the caller's one ingress row already written.
    ///
    /// `answer_timeout` is this call's wait for the target's answer, as in
    /// [`Dialer::dial_grant_for_entry`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn dial_principal_for_entry_with_trace(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        route_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        principal: &summrise_protocol::PrincipalCredential,
        principal_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        mcp: Value,
        trace: &str,
        answer_timeout: Duration,
    ) -> Result<Dialed, DialError> {
        let frame_id = crate::entry::mcp::forward::grant_frame_id(&mcp, self.next_frame);
        let issued = crate::entry::mcp::control::IssuedRoute {
            envelope: route.clone(),
            subkey: route_subkey.cloned(),
        };
        let now_ms = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        let deadline_ms = crate::entry::mcp::forward::forward_deadline_ms(&mcp, now_ms).min(
            now_ms.saturating_add(u64::try_from(answer_timeout.as_millis()).unwrap_or(u64::MAX)),
        );
        let payload = crate::entry::mcp::forward::principal_frame_payload(
            &mcp,
            principal,
            principal_subkey,
            &issued,
            trace,
            frame_id,
            Some(deadline_ms),
        )
        .map_err(|_| DialError::UnexpectedAnswer)?;
        self.dial_entry_payload_timed(route, key, frame_id, payload, answer_timeout)
            .await
    }

    /// Send one already-built entry payload on a freshly checked route and wait for its answer
    /// with the default [`DIAL_ANSWER_TIMEOUT`] (the entry's internal reads and other
    /// non-MCP-forward callers).
    pub(crate) async fn dial_entry_payload(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        frame_id: u64,
        payload: Value,
    ) -> Result<Dialed, DialError> {
        self.dial_entry_payload_timed(route, key, frame_id, payload, DIAL_ANSWER_TIMEOUT)
            .await
    }

    /// Send one already-built entry payload on a freshly checked route and wait up to
    /// `answer_timeout` for its answer.
    ///
    /// The MCP forward path passes the request's own per-call wait
    /// ([`crate::entry::mcp::forward::dial_wait`]): an ordinary `tools/call` waits 55 s and a
    /// `runs.*` call waits 625 s (outlasting the 600 s run ceiling), so a slow target answer is not
    /// cut at the 30 s default. A peer that still cannot answer in that window is the typed
    /// [`DialError::Timeout`].
    pub(crate) async fn dial_entry_payload_timed(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        frame_id: u64,
        payload: Value,
        answer_timeout: Duration,
    ) -> Result<Dialed, DialError> {
        let connect_started = std::time::Instant::now();
        let (mut channel, peer_id) = self
            .open_channel_for_route(route, key, "mcp", false)
            .await?;
        let connect_ms =
            Some(u64::try_from(connect_started.elapsed().as_millis()).unwrap_or(u64::MAX));
        self.next_frame = self.next_frame.saturating_add(1);
        let direct = channel.is_direct();
        let request = Frame {
            kind: Kind::Req,
            id: frame_id,
            payload,
        };
        let wait_started = std::time::Instant::now();
        channel
            .send_frame(&request)
            .await
            .map_err(DialError::Session)?;
        let answer = tokio::time::timeout(answer_timeout, channel.recv_frame())
            .await
            .map_err(|_| DialError::Timeout)?
            .map_err(DialError::Session)?;
        let wait_ms = Some(u64::try_from(wait_started.elapsed().as_millis()).unwrap_or(u64::MAX));
        if answer.kind != Kind::Res {
            return Err(DialError::UnexpectedAnswer);
        }
        Ok(Dialed {
            peer_id,
            direct,
            answer: answer.payload,
            connect_ms,
            wait_ms,
        })
    }

    /// Open one stream with a console grant: the stream twin of [`Dialer::dial`].
    ///
    /// Sends the `stream.request` open as a `Kind::Req` frame and returns the split
    /// channel without waiting for an answer: acceptance is the first `Kind::Stream`
    /// chunk, a pre-open refusal arrives as a `Kind::Res` error frame on the read
    /// half (the unary answer's shape), and a quiet-but-admitted stream simply
    /// sends nothing yet — the same no-ack open the retired console stream opener made.
    #[cfg(test)] // test-only dial seam; production entries use dial_stream_*_for_entry
    pub(crate) async fn dial_stream(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        entry: summrise_protocol::EntryCall,
        grant: summrise_core::grant::GrantEnvelope,
        call: &str,
    ) -> Result<DialedStream, DialError> {
        self.open_stream_with(
            route,
            key,
            None,
            None,
            entry,
            Some(CallAuthority::Grant(grant)),
            call,
            true,
            None,
        )
        .await
    }

    /// Open one stream with a principal credential, the entry-door twin of
    /// [`Dialer::dial_principal_for_entry`] (`ingress = false`: the door already
    /// wrote the caller-side row).
    #[allow(clippy::too_many_arguments)] // the grant certificate and the principal certificate are distinct authorities
    pub(crate) async fn dial_stream_principal_for_entry(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        certificate: Option<&summrise_protocol::SubkeyCertificate>,
        principal_certificate: Option<&summrise_protocol::SubkeyCertificate>,
        entry: summrise_protocol::EntryCall,
        principal: summrise_protocol::PrincipalCredential,
        call: &str,
    ) -> Result<DialedStream, DialError> {
        self.open_stream_with(
            route,
            key,
            certificate,
            principal_certificate,
            entry,
            Some(CallAuthority::Principal(Box::new(principal))),
            call,
            false,
            None,
        )
        .await
    }

    /// Open one terminal stream with a one-tool child grant from the hub entry door (S2): the
    /// grant-authority stream twin of [`Dialer::dial_grant_for_entry`]. The entry already wrote
    /// its one `entry_route` row (`ingress = false`); the frame carries the shared 32-hex `trace`,
    /// the child grant and its certificate, and the route with its own certificate. The open is
    /// no-ack: a pre-open refusal arrives as a `Kind::Res` error frame on the read half.
    #[allow(clippy::too_many_arguments)] // route, key and the two certificates are distinct facts
    pub(crate) async fn dial_stream_grant_for_entry(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        route_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        grant: &summrise_protocol::GrantEnvelope,
        grant_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        entry: summrise_protocol::EntryCall,
        trace: &str,
        call: &str,
    ) -> Result<DialedStream, DialError> {
        self.open_stream_with(
            route,
            key,
            route_subkey,
            grant_subkey,
            entry,
            Some(CallAuthority::Grant(grant.clone())),
            call,
            false,
            Some(trace),
        )
        .await
    }

    /// The one stream open: the route checks and the connect are
    /// [`Dialer::open_channel_for_route`]'s, shared with the unary dial; this adds
    /// only the open frame (`{id, entry, authority, route}`, the unary payload's
    /// member names) and the split.
    #[allow(clippy::too_many_arguments)] // one argument per open fact, as dial_with
    async fn open_stream_with(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        route_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        authority_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        entry: summrise_protocol::EntryCall,
        authority: Option<CallAuthority>,
        call: &str,
        ingress: bool,
        trace: Option<&str>,
    ) -> Result<DialedStream, DialError> {
        let (mut channel, _target) = self
            .open_channel_for_route(route, key, call, ingress)
            .await?;
        let id = self.next_frame;
        self.next_frame = self.next_frame.saturating_add(1);
        let mut payload = serde_json::Map::new();
        payload.insert("id".to_owned(), Value::from(id));
        payload.insert(
            "entry".to_owned(),
            serde_json::to_value(entry).map_err(|_| DialError::UnexpectedAnswer)?,
        );
        if let Some(authority) = authority {
            let (member, value) = authority.member()?;
            payload.insert(member.to_owned(), value);
        }
        // The certificate that chained the authority's signer (the principal assertion's or the
        // child grant's) rides at the top level of the payload - the frame's `subkey` member -
        // while the route's sits inside the route value below: one frame, two slots, no
        // collision. Absent, the payload is byte-identical to the root path.
        if let Some(certificate) = authority_subkey {
            payload.insert("subkey".to_owned(), certificate.to_value());
        }
        let mut route_value =
            serde_json::to_value(route).map_err(|_| DialError::UnexpectedAnswer)?;
        if let Some(certificate) = route_subkey {
            if let Some(member) = route_value.as_object_mut() {
                member.insert("subkey".to_owned(), certificate.to_value());
            }
        }
        payload.insert("route".to_owned(), route_value);
        // S2: the entry's stream trace is additive; absent (the S3/S5 console-grant and principal
        // stream legs) the frame is byte-identical to today's payload.
        if let Some(trace) = trace {
            payload.insert("trace".to_owned(), Value::String(trace.to_owned()));
        }
        let request = Frame {
            kind: Kind::Req,
            id,
            payload: Value::Object(payload),
        };
        channel
            .send_frame(&request)
            .await
            .map_err(DialError::Session)?;
        let (send, recv) = channel.split();
        Ok(DialedStream { send, recv })
    }

    /// The shared dial prelude: every check, the ingress row and the connect both
    /// the unary dial and the stream open make, in the same order. Returns the
    /// authenticated channel and the route's target (which the channel's peer was
    /// checked against). The route is spent (one-shot) once the channel exists.
    async fn open_channel_for_route(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        call: &str,
        ingress: bool,
    ) -> Result<(Channel, String), DialError> {
        // The signature first: nothing in the grant is believed before its bytes are the key's.
        if !route.understood() {
            return Err(DialError::Route(RouteError::UnsupportedVersion));
        }
        let signature = hex_decode(&route.signature).map_err(|_| DialError::BadSignature)?;
        let signature = Signature::from_slice(&signature).map_err(|_| DialError::BadSignature)?;
        key.verify_strict(route.canonical_message().as_bytes(), &signature)
            .map_err(|_| DialError::BadSignature)?;

        let body = &route.route_grant;
        let own = self.link.peer_id();
        if body.caller != own {
            return Err(DialError::CallerMismatch);
        }
        if body.target == own {
            return Err(DialError::SamePeer);
        }
        // A revoked identity is never dialed: no note, no punch, no device call. This device's
        // own revocation stops it dialing at all (it can never be un-revoked).
        if self.revocations.is_revoked(&own) {
            eprintln!("summrise-device: this device's mesh identity is revoked; it stops dialing");
            return Err(DialError::RevokedPeer);
        }
        if self.revocations.is_revoked(&body.target) {
            let audit = crate::mcp::Audit::new(&self.link.data);
            crate::ops_console::ingress_refused_row(&audit, &body.target, call, "revoked_peer")
                .await;
            return Err(DialError::RevokedPeer);
        }
        let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        if now >= body.expires_at_ms {
            return Err(DialError::Expired);
        }
        self.forget_expired_routes(now);
        if self.used.contains_key(&body.id) {
            return Err(DialError::Reused);
        }

        // One ingress/routing row, and no authorization row: the target decides. A door that
        // already wrote it (the entry node, with the browser's call id) passes `false`.
        if ingress {
            let audit = crate::mcp::Audit::new(&self.link.data);
            crate::ops_console::ingress_row(&audit, &body.target, call).await;
        }

        if self.session.is_none() {
            // Client-only: the dialer never serves a channel (`serve` owns the device's one
            // serving session), so this outbound session must not publish a registration under
            // the device's peer id and replace the served broker entry with an unserved port.
            let joined =
                MeshSession::join_client(self.link.identity.clone(), self.link.mesh_config())
                    .await
                    .map_err(DialError::Session)?;
            self.session = Some(joined);
        }
        let session = self.session.as_mut().expect("the session was just joined");
        // The signed route already names the target's candidates; connecting with them skips the
        // second broker lookup the dialer used to make (the route issuer asked moments earlier).
        // An empty or TCP-only list falls back to the broker lookup inside the session.
        let seeded = route_dial_candidates(route);
        let channel = if seeded.is_empty() {
            session.connect_as_client(&body.target, now).await
        } else {
            session
                .connect_as_client_with_candidates(&body.target, now, seeded)
                .await
        }
        .map_err(DialError::Session)?;
        if channel.peer_id() != body.target {
            return Err(DialError::TargetMismatch);
        }
        // Spent only once there is an authenticated channel to the grant's target: a connect that
        // failed opened nothing, so a transient failure must not consume the one-shot route.
        self.used.insert(body.id.clone(), body.expires_at_ms);
        Ok((channel, body.target.clone()))
    }

    /// The one dial: the checks and the frame, with the authority member the caller holds.
    ///
    /// `ingress` says who writes the caller-side routing row: the dial itself, or a door that
    /// already did (the entry node). It never changes the frame or the checks.
    // Each parameter is a distinct per-call input (grant, key, carriage, payload, authority,
    // call name, ingress owner); a struct would only rename the same list.
    #[allow(clippy::too_many_arguments)]
    async fn dial_with(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        certificate: Option<&summrise_protocol::SubkeyCertificate>,
        principal_certificate: Option<&summrise_protocol::SubkeyCertificate>,
        mcp: Value,
        authority: Option<CallAuthority>,
        call: &str,
        ingress: bool,
        answer_timeout: Duration,
    ) -> Result<Dialed, DialError> {
        let connect_started = std::time::Instant::now();
        let (mut channel, peer_id) = self
            .open_channel_for_route(route, key, call, ingress)
            .await?;
        let connect_ms =
            Some(u64::try_from(connect_started.elapsed().as_millis()).unwrap_or(u64::MAX));
        let direct = channel.is_direct();

        // Today's `{id,mcp,grant}` plus the optional `route` member; an absent grant is omitted,
        // not sent as null, so a legacy frame's bytes do not change.
        //
        // The frame id is the call's own JSON-RPC id when it has one: the answer echoes it, so a
        // reader can join the caller's row and the target's answer without a second counter.
        let frame_id = mcp
            .get("id")
            .and_then(Value::as_u64)
            .unwrap_or(self.next_frame);
        self.next_frame = self.next_frame.saturating_add(1);
        let mut payload = serde_json::Map::new();
        payload.insert(
            "id".to_owned(),
            mcp.get("id").cloned().unwrap_or(Value::Null),
        );
        payload.insert("mcp".to_owned(), mcp);
        if let Some(authority) = authority {
            let (member, value) = authority.member()?;
            payload.insert(member.to_owned(), value);
        }
        // The certificate that chained the principal assertion's signer rides at the top
        // level of the payload - the frame's `subkey` member - while the route's sits
        // inside the route value below: one frame, two slots, no collision. Absent, the
        // payload is byte-identical to the root path.
        if let Some(certificate) = principal_certificate {
            payload.insert("subkey".to_owned(), certificate.to_value());
        }
        let mut route = serde_json::to_value(route).map_err(|_| DialError::UnexpectedAnswer)?;
        // The certificate that chained this route's signer rides as a sibling member of the
        // route value, beside `route_grant` and `signature` - the one re-serialization point
        // for the wire. Absent, the payload is byte-identical to the root path; the envelope's
        // own readers ignore the unknown member either way.
        if let Some(certificate) = certificate {
            if let Some(member) = route.as_object_mut() {
                member.insert("subkey".to_owned(), certificate.to_value());
            }
        }
        payload.insert("route".to_owned(), route);
        let request = Frame {
            kind: Kind::Req,
            id: frame_id,
            payload: Value::Object(payload),
        };
        let wait_started = std::time::Instant::now();
        channel
            .send_frame(&request)
            .await
            .map_err(DialError::Session)?;
        let answer = tokio::time::timeout(answer_timeout, channel.recv_frame())
            .await
            .map_err(|_| DialError::Timeout)?
            .map_err(DialError::Session)?;
        let wait_ms = Some(u64::try_from(wait_started.elapsed().as_millis()).unwrap_or(u64::MAX));
        if answer.kind != Kind::Res {
            return Err(DialError::UnexpectedAnswer);
        }
        Ok(Dialed {
            peer_id,
            direct,
            answer: answer.payload,
            connect_ms,
            wait_ms,
        })
    }
}

/// Serve every inbound channel of `session` through `server`, until the endpoint closes.
///
/// `device_id` is the id a frame's grant must name: this device's peer id.
pub(crate) async fn serve(
    half: ServeHalf,
    server: DeviceServer,
    key: VerifyingKey,
    device_id: String,
) -> Result<(), MeshError> {
    // The session's relay-note poller asks this before it takes a serve slot: the predicate is
    // the console's signed snapshot, and the mesh itself stays policy-free.
    let revocations = server.revocations().clone();
    let filter: summrise_mesh::PeerFilter =
        std::sync::Arc::new(move |peer: &str| !revocations.is_revoked(peer));
    // One in-flight call registry per served mesh session, so an explicit cancel arriving on a
    // different channel (or a channel close) can reach the running call's `CallControl` (O10).
    let calls = Arc::new(CallRegistry::default());
    half.serve_with_cap_and_filter(
        HANDSHAKE_TIMEOUT,
        filter,
        move |peer, channel| {
            let server = server.clone();
            let device_id = device_id.clone();
            let key = key;
            let calls = Arc::clone(&calls);
            async move { handle_channel(&server, &key, &device_id, peer, channel, calls).await }
        },
        summrise_mesh::MAX_SERVED_SESSIONS,
    )
    .await
    .map_err(MeshError::Session)
}

/// Answer every request frame on one channel until the peer disconnects.
///
/// The channel is authenticated and pinned by the session before this is called: the peer's key is
/// the one the hello proved, so what is left to check is the grant the frame carries.
async fn handle_channel(
    server: &DeviceServer,
    key: &VerifyingKey,
    device_id: &str,
    peer: String,
    channel: Channel,
    calls: Arc<CallRegistry>,
) {
    // A revoked peer is closed at handler entry, before any frame is read: the channel is
    // authenticated but the identity behind it is revoked, and nothing it sends is worth parsing.
    if server.revocations().is_revoked(&peer) {
        eprintln!("summrise-device: closing a mesh channel from a revoked peer");
        return;
    }
    // A device whose own identity was revoked cannot be un-revoked: it stops serving the mesh.
    if server.revocations().is_revoked(device_id) {
        eprintln!("summrise-device: this device's mesh identity is revoked; it stops serving");
        return;
    }
    // The channel is split (C5a-S3): the receive loop below and every producer
    // task write concurrently. Unary answers and stream chunks share the one
    // send half behind a mutex taken per frame — never across a producer's wait.
    let (send_half, mut recv_half) = channel.split();
    let send = Arc::new(tokio::sync::Mutex::new(send_half));
    // Live producers by frame id, with the cancellation flag the loop sets when
    // the channel ends (the entry went away mid-stream).
    let mut producers: HashMap<u64, (JoinHandle<()>, Arc<std::sync::atomic::AtomicBool>)> =
        HashMap::new();
    // Channel close is the caller-disconnect signal: every in-flight generic call observes it and
    // cancels its tool; a group-RPC handler is dropped so the forward to the target is cancelled
    // and the target sees its channel close (O10).
    let (closed_tx, closed_rx) = tokio::sync::watch::channel(false);
    while let Ok(frame) = recv_half.recv_frame().await {
        producers.retain(|_, (handle, _)| !handle.is_finished());
        match frame.kind {
            // Hostless group RPC rides the mesh in its own namespace
            // (`{"hostless":{"op","params","id"}}`), beside the legacy host bridge. The single
            // top-level `hostless` key decides; a hostless frame never reaches stream/MCP
            // admission or the legacy `{"group":...}` host. The peer is the channel's
            // authenticated identity, never a payload field.
            // Hostless read-only observation (`observe.follow`): one long-lived subscription
            // stream. Admitted like a direct call (member + canonical epoch, target self only);
            // after admission the producer writes `Kind::Stream` frames on this channel until it
            // ends or the subscriber's channel closes (which closes the lease and stops the
            // producer). A pre-open refusal is one `Kind::Res` hostless error envelope.
            Kind::Req
                if crate::group::hostless::protocol::is_hostless_payload(&frame.payload)
                    && frame
                        .payload
                        .get("hostless")
                        .and_then(|hostless| hostless.get("op"))
                        .and_then(Value::as_str)
                        == Some("observe.follow") =>
            {
                let payload = frame.payload.clone();
                let frame_id = frame.id;
                let peer = peer.clone();
                let send = Arc::clone(&send);
                let closed = closed_rx.clone();
                tokio::spawn(async move {
                    crate::observe::group::serve_follow(peer, payload, frame_id, send, closed)
                        .await;
                });
            }
            Kind::Req if crate::group::hostless::protocol::is_hostless_payload(&frame.payload) => {
                let payload = frame.payload.clone();
                let frame_id = frame.id;
                let peer = peer.clone();
                let send = Arc::clone(&send);
                let mut closed = closed_rx.clone();
                tokio::spawn(async move {
                    // The channel close is the caller-disconnect signal for a hostless call: a
                    // cancel control rides into the target call, so an in-flight tool stops and
                    // its audit row ends `cancelled`; after a bounded drain the answer (which no
                    // caller is left to read) is dropped.
                    let control = crate::remote::CallControl::new(u64::MAX);
                    let mut reply_fut = std::pin::pin!(answer_hostless_frame_controlled(
                        &peer,
                        &payload,
                        Some(control.clone()),
                    ));
                    let reply = tokio::select! {
                        reply = &mut reply_fut => reply,
                        _ = async {
                            while closed.changed().await.is_ok() {
                                if *closed.borrow() {
                                    return;
                                }
                            }
                        } => {
                            control.cancel(crate::remote::CancelReason::CallerDisconnected);
                            let _ = tokio::time::timeout(
                                crate::remote::CANCEL_DRAIN_GRACE,
                                &mut reply_fut,
                            )
                            .await;
                            return;
                        }
                    };
                    let response = Frame {
                        kind: Kind::Res,
                        id: frame_id,
                        payload: reply,
                    };
                    let _ = send.lock().await.send_frame(&response).await;
                });
            }
            // Group control RPC rides the mesh in its own namespace. The top-level `group`
            // key decides, and it is checked first: a group frame (including a malformed or
            // mixed one) is answered here and never reaches stream/MCP admission, the audit
            // log or `remote::admit`. The peer is the channel's authenticated identity.
            Kind::Req if is_group_payload(&frame.payload) => {
                let payload = frame.payload.clone();
                let frame_id = frame.id;
                let peer = peer.clone();
                let send = Arc::clone(&send);
                let mut closed = closed_rx.clone();
                tokio::spawn(async move {
                    // A caller that disconnected mid-RPC gets no answer; dropping this future
                    // cancels the forward it was awaiting (and the target sees its channel close).
                    let reply = tokio::select! {
                        reply = answer_group_frame(&peer, &payload) => reply,
                        _ = async {
                            while closed.changed().await.is_ok() {
                                if *closed.borrow() {
                                    return;
                                }
                            }
                        } => return,
                    };
                    let response = Frame {
                        kind: Kind::Res,
                        id: frame_id,
                        payload: reply,
                    };
                    let _ = send.lock().await.send_frame(&response).await;
                });
            }
            // An explicit best-effort cancel frame: `{id, cancel: {trace, reason?}}`. It is not an
            // MCP call and needs no grant: it can only stop work a caller already started, and the
            // trace is a 128-bit unguessable join key. A cancel for an unknown or finished trace
            // answers `cancelled: false`, so a caller can tell a hit from a miss.
            Kind::Req if frame.payload.get("cancel").is_some() => {
                let cancel = frame.payload.get("cancel");
                let trace = cancel
                    .and_then(|cancel| cancel.get("trace"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let reason = match cancel
                    .and_then(|cancel| cancel.get("reason"))
                    .and_then(Value::as_str)
                {
                    Some("disconnect") => remote::CancelReason::CallerDisconnected,
                    _ => remote::CancelReason::CallerCancelled,
                };
                let cancelled = calls.cancel(trace, reason);
                let response = Frame {
                    kind: Kind::Res,
                    id: frame.id,
                    payload: serde_json::json!({
                        "id": frame.id,
                        "result": { "cancelled": cancelled, "trace": trace },
                    }),
                };
                if send.lock().await.send_frame(&response).await.is_err() {
                    break;
                }
            }
            Kind::Req if stream::is_stream_open(&frame.payload) => {
                match stream::answer_stream_open(
                    server,
                    key,
                    device_id,
                    &peer,
                    &frame,
                    producers.contains_key(&frame.id),
                )
                .await
                {
                    stream::StreamOpen::Opened(opened) => {
                        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
                        let handle = match opened {
                            stream::OpenedStream::Terminal {
                                session,
                                cursor,
                                audit_id,
                            } => {
                                let sink: Arc<dyn stream::StreamSink> = Arc::new(
                                    stream::MeshChannelSink::new(Arc::clone(&send), frame.id),
                                );
                                tokio::spawn(stream::run_terminal_stream(
                                    server.clone(),
                                    peer.clone(),
                                    device_id.to_owned(),
                                    session,
                                    cursor,
                                    audit_id,
                                    sink,
                                    Arc::clone(&cancelled),
                                ))
                            }
                            stream::OpenedStream::Events { cursor, audit_id } => {
                                tokio::spawn(stream::run_event_follow(
                                    server.clone(),
                                    peer.clone(),
                                    device_id.to_owned(),
                                    frame.id,
                                    cursor,
                                    audit_id,
                                    Arc::clone(&send),
                                    Arc::clone(&cancelled),
                                ))
                            }
                        };
                        producers.insert(frame.id, (handle, cancelled));
                    }
                    stream::StreamOpen::Refuse(payload) => {
                        let response = Frame {
                            kind: Kind::Res,
                            id: frame.id,
                            payload,
                        };
                        if send.lock().await.send_frame(&response).await.is_err() {
                            break;
                        }
                    }
                }
            }
            Kind::Req => {
                // Each generic request runs in its own task so the receive loop keeps reading: it
                // sees the channel close (caller disconnect) and an explicit cancel frame while a
                // long tool still executes, and can cancel that tool's control (O10). Every reply
                // echoes the frame id, so concurrent answers stay correlated.
                let payload = frame.payload.clone();
                let frame_id = frame.id;
                let server = server.clone();
                let device_id = device_id.to_owned();
                let peer = peer.clone();
                let key = *key;
                let send = Arc::clone(&send);
                let calls = Arc::clone(&calls);
                let closed = closed_rx.clone();
                tokio::spawn(async move {
                    // The route is a member of the payload this transport authenticated, so it is
                    // read here with the peer the channel proved. S5 P4 retired `SUMMRISE_P5_MESH`:
                    // a frame carrying a route binds it (and a bad or foreign route is refused),
                    // always.
                    let route = payload.get("route").map(|value| RouteDoor {
                        route: value,
                        peer: &peer,
                        pin: crate::node::current_pin(),
                    });
                    // The principal door is built here, once, from the process facts a test cannot
                    // inject through the frame: the target this device serves, the boot's pin and
                    // the replay log. S5 P4 retired `SUMMRISE_C1_VERIFY`: the principal credential
                    // is verified, always.
                    let target = format!("mcp:{device_id}");
                    let principal =
                        remote::PrincipalDoor::new(&target, server.principal_replay(), Some(key));
                    let mut closed = Some(closed);
                    let Some(reply) = answer_inner(
                        &server,
                        &key,
                        &device_id,
                        &peer,
                        &payload,
                        route.as_ref(),
                        Some(&principal),
                        Some(&calls),
                        closed.as_mut(),
                    )
                    .await
                    else {
                        return;
                    };
                    let response = Frame {
                        kind: Kind::Res,
                        id: frame_id,
                        payload: reply,
                    };
                    let _ = send.lock().await.send_frame(&response).await;
                });
            }
            // Any other frame is ignored rather than refused: the session's own
            // frames (a challenge, a hello, a response) are the transport's
            // business, and a response is not a question.
            _ => {}
        }
    }
    // The channel ended: signal the in-flight calls first so a running tool cancels itself
    // (caller disconnect, O10), then cancel every producer so each writes its audit end instead
    // of hanging on a write half nobody reads.
    let _ = closed_tx.send(true);
    for (_, cancelled) in producers.values() {
        cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    for (_, (handle, _)) in producers {
        let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
    }
}

/// Start the mesh link: join, serve, and re-join on failure until the task is aborted.
///
/// A build that pins no usable root key refuses to arm the link at all: every frame would be
/// unverifiable, and serving them would be a worse failure than not serving.
pub(crate) fn spawn(link: MeshLink, server: DeviceServer, dial_slot: DialSlot) -> JoinHandle<()> {
    match crate::build_pin::pinned_console_key() {
        Ok(key) => tokio::spawn(run(link, server, key, dial_slot)),
        Err(error) => {
            eprintln!("summrise-device: the mesh link is disabled: {error}");
            tokio::spawn(async {})
        }
    }
}

/// Join and serve forever, with the console link's backoff between attempts.
async fn run(link: MeshLink, server: DeviceServer, key: VerifyingKey, dial_slot: DialSlot) {
    let mut attempt: u8 = 1;
    let mut generation: u64 = 0;
    loop {
        match link.join().await {
            Ok(session) => {
                // A join that worked is a link that was up: a later failure starts the backoff over
                // rather than resuming where an earlier outage left it.
                attempt = 1;
                let device_id = link.peer_id();
                // The serve half must be taken before the session moves into the dial
                // handle; publishing that handle is what lets this same session dial out.
                let half = session.serve_half();
                let serving = tokio::spawn(serve(half, server.clone(), key, device_id));
                let handle = DialHandle::new(session);
                generation = generation.saturating_add(1);
                dial_slot.publish(generation, handle);
                match serving.await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        eprintln!("summrise-device: the mesh link is down: {error}");
                    }
                    Err(error) => {
                        eprintln!("summrise-device: the mesh link is down: {error}");
                    }
                }
                // Serve is over (including a panicked serve task): this generation's
                // session is dead, so clear its handle before backing off and
                // re-joining. A reader that snapshots in the window must see no live
                // handle, not the stale one; the next join publishes generation+1.
                dial_slot.clear();
            }
            Err(error) => eprintln!(
                "summrise-device: cannot join the mesh at {}: {error}",
                link.broker_list()
            ),
        }
        let delay = backoff(attempt);
        tokio::time::sleep(Duration::from_millis(delay)).await;
        attempt = attempt.saturating_add(1);
    }
}

#[cfg(test)]
mod tests;
