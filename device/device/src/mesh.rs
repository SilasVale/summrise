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
//! path reads the slot). The P5 one-shot route dial ([`Dialer`]) keeps its own second session
//! with the same identity. That dial is gated by `SUMMRISE_P5_DIAL=1` and consumes a
//! signed [`RouteGrantEnvelope`]: the grant names the peer to dial, and the channel's authenticated
//! key must be that peer before a frame is sent. The caller decides nothing: it writes one
//! ingress/routing row and the target's own admission pass makes the authorization decision.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{json, Value};
use tokio::task::JoinHandle;

use summrise_core::mesh::backoff;
use summrise_mesh::keys::hex_decode;
use summrise_mesh::{
    parse_relay_list, BrokerEndpoint, BrokerTrust, Channel, DialHandle, Frame, Identity, Kind,
    MeshConfig, MeshSession, ServeHalf, SessionError,
};
use summrise_protocol::route::{RouteError, RouteGrantEnvelope};

use crate::config::{Config, MESH_BROKER_PIN_FLAG, MESH_BROKER_PIN_NEXT_FLAG};
use crate::console;
use crate::identity;
use crate::mcp::{Arrival, Caller, DeviceServer};
use crate::remote::{self, RemoteFrame, RouteDoor};

/// How long one authenticated QUIC handshake may take before the connection is closed.
///
/// It covers the whole authentication — the handshake, the challenge this side issues, the hello it
/// reads back and the challenge and signature checks — the same window the console channel uses for
/// a connection it must not let hold the accept loop.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// The one timeout `Path` uses for both the rendezvous wait and the punch.
const PUNCH_TIMEOUT_MS: u64 = 5_000;

/// How long one dialed call waits for its answer.
///
/// The console channel's reply budget is the same order (30 s): a dial is one request and one
/// answer, and a peer that cannot answer in this window is a typed timeout, never a blind retry.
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
    /// Whether `SUMMRISE_P5_DIAL=1`: this device may dial a peer on a second session.
    ///
    /// Off is the default, and off is byte-for-byte today's serving link: no second session is
    /// joined and no route is read.
    dial: bool,
    /// Whether `SUMMRISE_P5_MESH=1`: a served frame's `route` member is read and bound.
    ///
    /// Off is the default, and off is byte-for-byte today's serving link: the member is ignored
    /// and the existing console-channel grant path decides, exactly as a device that predates P5.
    route: bool,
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
            dial: crate::config::p5_dial_enabled(),
            route: crate::remote::p5_mesh_enabled(),
            data: config.data.clone(),
        }))
    }

    /// This device's peer id: the identity's public key in hex.
    pub(crate) fn peer_id(&self) -> String {
        self.identity.public_hex()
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
fn broker_trust(config: &Config) -> Result<BrokerTrust, MeshError> {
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
    /// `SUMMRISE_P5_DIAL` is not `1`: nothing was opened, read or written.
    Disabled,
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
    /// The peer did not answer within [`DIAL_ANSWER_TIMEOUT`].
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
            Self::Disabled => f.write_str("the mesh dial is disabled (SUMMRISE_P5_DIAL is not 1)"),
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
    pub(crate) async fn dial(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        mcp: Value,
        grant: Option<summrise_core::grant::GrantEnvelope>,
        call: &str,
    ) -> Result<Dialed, DialError> {
        let authority = grant.map(CallAuthority::Grant);
        self.dial_with(route, key, mcp, authority, call, true).await
    }

    /// Dial with the portable principal credential a browser entry forwards.
    ///
    /// The route is the same routing fact and the checks are the same; only the authority member
    /// of the frame differs. The credential is forwarded unchanged: the target runs its one
    /// admission pass, its one `authorize` and its one audit pair, exactly as for a grant.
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
            mcp,
            Some(CallAuthority::Principal(Box::new(principal))),
            call,
            true,
        )
        .await
    }

    /// Dial with a principal credential from the entry door, which already wrote the one
    /// caller-side ingress row with the browser's call id.
    ///
    /// Otherwise identical to [`Dialer::dial_principal`]: the target still runs its one admission
    /// pass, one `authorize` and one audit pair. The row is written once, by the door that knows
    /// the id the page will correlate with.
    pub(crate) async fn dial_principal_for_entry(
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
            mcp,
            Some(CallAuthority::Principal(Box::new(principal))),
            call,
            false,
        )
        .await
    }

    /// The one dial: the checks and the frame, with the authority member the caller holds.
    ///
    /// `ingress` says who writes the caller-side routing row: the dial itself, or a door that
    /// already did (the entry node). It never changes the frame or the checks.
    async fn dial_with(
        &mut self,
        route: &RouteGrantEnvelope,
        key: &VerifyingKey,
        mcp: Value,
        authority: Option<CallAuthority>,
        call: &str,
        ingress: bool,
    ) -> Result<Dialed, DialError> {
        // One gate, first: with the flag off nothing is read, opened or written.
        if !self.link.dial {
            return Err(DialError::Disabled);
        }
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
            let joined = MeshSession::join(self.link.identity.clone(), self.link.mesh_config())
                .await
                .map_err(DialError::Session)?;
            self.session = Some(joined);
        }
        let session = self.session.as_mut().expect("the session was just joined");
        let mut channel = session
            .connect(&body.target, now)
            .await
            .map_err(DialError::Session)?;
        let direct = channel.is_direct();
        let peer_id = channel.peer_id().to_owned();
        if peer_id != body.target {
            return Err(DialError::TargetMismatch);
        }
        // Spent only once there is an authenticated channel to the grant's target: a connect that
        // failed opened nothing, so a transient failure must not consume the one-shot route.
        self.used.insert(body.id.clone(), body.expires_at_ms);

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
        let route = serde_json::to_value(route).map_err(|_| DialError::UnexpectedAnswer)?;
        payload.insert("route".to_owned(), route);
        let request = Frame {
            kind: Kind::Req,
            id: frame_id,
            payload: Value::Object(payload),
        };
        channel
            .send_frame(&request)
            .await
            .map_err(DialError::Session)?;
        let answer = tokio::time::timeout(DIAL_ANSWER_TIMEOUT, channel.recv_frame())
            .await
            .map_err(|_| DialError::Timeout)?
            .map_err(DialError::Session)?;
        if answer.kind != Kind::Res {
            return Err(DialError::UnexpectedAnswer);
        }
        Ok(Dialed {
            peer_id,
            direct,
            answer: answer.payload,
        })
    }
}

/// The one authority a dialed frame carries: today's console grant, or the portable principal
/// credential a browser entry forwards. Exactly one is ever present.
enum CallAuthority {
    /// The console-signed capability grant (the shipped path).
    Grant(summrise_core::grant::GrantEnvelope),
    /// The portable principal credential (P5-5's entry node forwards it unchanged). Boxed: it is
    /// several times the grant's size and travels once per call.
    Principal(Box<summrise_protocol::PrincipalCredential>),
}

impl CallAuthority {
    /// The frame member this authority travels as, with its wire value.
    ///
    /// A serialization failure is the dial's own `UnexpectedAnswer`: the caller never sent a
    /// malformed authority, so nothing about the peer's answer is involved.
    fn member(self) -> Result<(&'static str, Value), DialError> {
        match self {
            CallAuthority::Grant(grant) => Ok((
                "grant",
                serde_json::to_value(grant).map_err(|_| DialError::UnexpectedAnswer)?,
            )),
            CallAuthority::Principal(principal) => Ok((
                "principal",
                serde_json::to_value(*principal).map_err(|_| DialError::UnexpectedAnswer)?,
            )),
        }
    }
}
/// The shared slot a serving session publishes its dial handle into, per join generation.
///
/// `run` takes the session's [`ServeHalf`] first, moves the session into a
/// [`DialHandle`] and publishes it here with a fresh generation on every re-join;
/// when that session stops serving, `run` clears the handle (generation kept):
/// a `None` handle is the dead-session signal a reader must refuse on, because
/// the generation alone cannot distinguish live from dead between publishes.
/// a reader (the entry target path) compares generations and drops channels
/// dialed under an older one, because that session is dead.
#[derive(Clone, Default)]
pub(crate) struct DialSlot {
    inner: Arc<Mutex<DialSlotInner>>,
}

#[derive(Default)]
struct DialSlotInner {
    generation: u64,
    handle: Option<DialHandle>,
}

impl DialSlot {
    pub(crate) fn new() -> DialSlot {
        DialSlot::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DialSlotInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Publish `handle` as the dial handle of `generation`, replacing any older one.
    pub(crate) fn publish(&self, generation: u64, handle: DialHandle) {
        let mut inner = self.lock();
        inner.generation = generation;
        inner.handle = Some(handle);
    }

    /// Drop the current handle without advancing the generation: the session that
    /// published it has stopped serving, so a reader must not dial it as if live.
    /// The generation is retained so the next publish is still strictly newer.
    pub(crate) fn clear(&self) {
        let mut inner = self.lock();
        inner.handle = None;
    }

    /// The current generation and dial handle, if a session has joined.
    #[allow(dead_code)] // the entry target reader lands with C3-5 S3; this slice is the publish side
    pub(crate) fn snapshot(&self) -> (u64, Option<DialHandle>) {
        let inner = self.lock();
        (inner.generation, inner.handle.clone())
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
    route_enabled: bool,
) -> Result<(), MeshError> {
    // The session's relay-note poller asks this before it takes a serve slot: the predicate is
    // the console's signed snapshot, and the mesh itself stays policy-free.
    let revocations = server.revocations().clone();
    let filter: summrise_mesh::PeerFilter =
        std::sync::Arc::new(move |peer: &str| !revocations.is_revoked(peer));
    half.serve_with_cap_and_filter(
        HANDSHAKE_TIMEOUT,
        filter,
        move |peer, channel| {
            let server = server.clone();
            let device_id = device_id.clone();
            let key = key;
            async move {
                handle_channel(&server, &key, &device_id, peer, channel, route_enabled).await
            }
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
    mut channel: Channel,
    route_enabled: bool,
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
    while let Ok(frame) = channel.recv_frame().await {
        // Only a request is answered. A frame that is not one is ignored rather than refused: the
        // session's own frames (a challenge, a hello, a response) are the transport's business, and
        // a response is not a question.
        if frame.kind != Kind::Req {
            continue;
        }
        // The route is a member of the payload this transport authenticated, so it is read here
        // with the peer the channel proved. With the flag off no route door is built at all: the
        // member is ignored, byte-for-byte the pre-P5 serving path.
        let route = route_enabled
            .then(|| frame.payload.get("route"))
            .flatten()
            .map(|value| RouteDoor {
                route: value,
                peer: &peer,
                pin: crate::node::current_pin(),
            });
        // The principal door is built here, once, from the process facts a test cannot inject
        // through the frame: the target this device serves, the boot's pin and the replay log.
        let target = format!("mcp:{device_id}");
        let principal = server.c1_verify().then(|| remote::PrincipalDoor {
            target: &target,
            pin: crate::node::current_pin(),
            replay: server.principal_replay(),
            root_key: Some(*key),
        });
        let Some(reply) = answer(
            server,
            key,
            device_id,
            &peer,
            &frame.payload,
            route.as_ref(),
            principal.as_ref(),
        )
        .await
        else {
            continue;
        };
        let response = Frame {
            kind: Kind::Res,
            id: frame.id,
            payload: reply,
        };
        if channel.send_frame(&response).await.is_err() {
            return;
        }
    }
}

/// Admit one request frame's grant and run its request, or answer the refusal.
///
/// `None` means the payload was not a remote frame at all, so there is nothing to correlate an
/// answer with; the connection stays open for the next frame.
async fn answer(
    server: &DeviceServer,
    key: &VerifyingKey,
    device_id: &str,
    peer: &str,
    payload: &Value,
    route: Option<&RouteDoor<'_>>,
    principal: Option<&remote::PrincipalDoor<'_>>,
) -> Option<Value> {
    let frame: RemoteFrame = match serde_json::from_value(payload.clone()) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("summrise-device: a mesh peer sent a malformed frame: {error}");
            return None;
        }
    };

    let request_id = frame
        .mcp
        .as_ref()
        .and_then(|mcp| mcp.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    let tool = frame
        .mcp
        .as_ref()
        .and_then(remote::requested_tool)
        .map(str::to_owned);

    let admitted = match remote::admit_mesh(
        &frame,
        device_id,
        Some(key),
        crate::http::now_ms(),
        server.nonces(),
        principal,
        route,
        Some(&remote::PeerDoor {
            peer,
            revocations: server.revocations(),
        }),
    ) {
        Ok(envelope) => envelope,
        Err(refusal) => {
            server
                .audit_refused(
                    tool.as_deref().unwrap_or("(unknown)"),
                    refusal.detail(),
                    Arrival::Mesh,
                    Some(peer),
                )
                .await;
            return Some(json!({
                "id": frame.id,
                "error": remote::jsonrpc_error(
                    request_id,
                    remote::GRANT_REFUSAL_CODE,
                    refusal.message(),
                ),
            }));
        }
    };

    let caller = match &admitted {
        remote::Admitted::Grant(envelope) => Caller::Granted {
            grant: &envelope.grant,
            arrival: Arrival::Mesh,
            peer: Some(peer),
            trace: frame.trace.as_deref(),
        },
        remote::Admitted::Token(scope) => Caller::Console {
            token_id: &scope.token_id,
            scopes: &scope.scopes,
            allow_destructive: scope.allow_destructive,
            arrival: Arrival::Mesh,
            trace: frame.trace.as_deref(),
        },
        remote::Admitted::Principal(principal) => Caller::Principal {
            principal,
            arrival: Arrival::Mesh,
            trace: frame.trace.as_deref(),
        },
    };
    let Some(mcp) = frame.mcp.as_ref() else {
        // The mesh carries MCP exchanges only; a frame without one is malformed for this transport.
        return None;
    };
    let response = server.handle(mcp, caller).await;
    if response.get("error").is_some() {
        Some(json!({ "id": frame.id, "error": response }))
    } else {
        Some(json!({ "id": frame.id, "result": response }))
    }
}

/// Start the mesh link: join, serve, and re-join on failure until the task is aborted.
///
/// A build that pins no usable console key refuses to arm the link at all: every frame would be
/// unverifiable, and serving them would be a worse failure than not serving.
pub(crate) fn spawn(link: MeshLink, server: DeviceServer, dial_slot: DialSlot) -> JoinHandle<()> {
    match console::pinned_console_key() {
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
                let serving = tokio::spawn(serve(half, server.clone(), key, device_id, link.route));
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
mod tests {
    use std::fs;
    use std::sync::{Arc, Mutex};

    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;
    use summrise_core::grant::{canonical_message, Grant, GrantEnvelope};
    use summrise_core::mesh::PathState;
    use summrise_mesh::broker::Broker;
    use summrise_mesh::relay::RelayServer;
    use summrise_mesh::rendezvous::{now_ms, Candidate, CandidateKind, Rendezvous};
    use summrise_mesh::REGISTRATION_TTL_MS;
    use summrise_protocol::route::{
        CandidateKind as RouteCandidateKind, RouteCandidate, RouteGrantEnvelope, RouteGrantV1,
    };
    use summrise_protocol::{ServiceName, ServiceRef, UriScheme};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, UdpSocket};
    use tokio::time::timeout;

    use super::*;
    use crate::capabilities::terminal;
    use crate::test_support::TempDir;

    /// How long a test waits for something that must happen.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// The punch budget the direct tests use: long enough for a loopback QUIC handshake.
    const DIRECT_PUNCH_TIMEOUT_MS: u64 = 2_000;

    /// The punch budget the forced-relay test uses: long enough to fail, short enough to be quick.
    const DEAD_PUNCH_TIMEOUT_MS: u64 = 300;

    const SIGNING_SEED: [u8; 32] = [0x51; 32];

    fn signing() -> SigningKey {
        SigningKey::from_bytes(&SIGNING_SEED)
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// A real broker on an ephemeral loopback port, serving for the test's lifetime.
    async fn start_broker() -> String {
        let listener = TcpListener::bind("127.0.0.1:0")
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

    /// A real relay on an ephemeral loopback port, serving for the test's lifetime.
    async fn start_relay() -> SocketAddr {
        let bind: SocketAddr = "127.0.0.1:0".parse().expect("a loopback address");
        let server = RelayServer::bind(bind, Duration::from_secs(5))
            .await
            .expect("a relay");
        let address = server.local_addr();
        tokio::spawn(async move { server.run().await });
        address
    }

    /// One device instance: its own data directory, identity file, MCP handler and mesh link.
    struct Device {
        config: Config,
        server: DeviceServer,
        link: MeshLink,
        _dir: TempDir,
    }

    impl Device {
        fn peer_id(&self) -> String {
            self.link.peer_id()
        }
    }

    fn device_config(label: &str, broker: Option<&str>, relay: Option<&str>) -> (TempDir, Config) {
        let dir = TempDir::new(label);
        let install = dir.join("install");
        let data = dir.join("data");
        let files_root = dir.join("workspace");
        for path in [&install, &data, &files_root] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        let config = Config {
            install,
            data,
            port: 0,
            token_file: dir.join("token"),
            files_root,
            files_shared_root: None,
            release_version: None,
            release_sha: None,
            release_channel: None,
            supervised: false,
            console_url: None,
            console_token_file: None,
            console_allow_plaintext: false,
            mesh_broker: broker.map(str::to_owned),
            mesh_relay: relay.map(str::to_owned),
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            entry: crate::entry::EntryConfig::default(),
        };
        (dir, config)
    }

    fn device(label: &str, broker: &str, relay: Option<SocketAddr>) -> Device {
        let relay = relay.map(|address| address.to_string());
        let (dir, config) = device_config(label, Some(broker), relay.as_deref());
        let server = DeviceServer::new(&config, terminal::Limits::default());
        let link = MeshLink::from_config(&config)
            .expect("the fixture's facts build a link")
            .expect("the fixture names a broker");
        Device {
            config,
            server,
            link,
            _dir: dir,
        }
    }

    /// Two devices, the higher-keyed one dialing the other.
    ///
    /// The direct role is a function of the two keys — the higher key is the TLS client and dials,
    /// the lower is the server and accepts — so the fixture discovers which device dials instead of
    /// assuming, and asserts the rule it relies on.
    fn ordered(first: Device, second: Device) -> (Device, Device) {
        let (dialer, target) = if first.peer_id() > second.peer_id() {
            (first, second)
        } else {
            (second, first)
        };
        assert!(
            dialer.peer_id() > target.peer_id(),
            "the dialer is the higher key; the session computes the role from the two keys"
        );
        (dialer, target)
    }

    /// A joined pair: the target serving through the shipped [`serve`], the dialer connected to it.
    struct Pair {
        target: Device,
        /// Held for the lifetime of the pair: dropping the session closes the channel.
        _session: MeshSession,
        channel: Channel,
        _dialer: Device,
        _serving: JoinHandle<Result<(), MeshError>>,
    }

    impl Pair {
        /// Send one frame and read its answer.
        async fn ask(&mut self, mcp: Value, grant: Option<GrantEnvelope>) -> Value {
            let payload = match grant {
                Some(grant) => json!({ "id": 7, "mcp": mcp, "grant": grant }),
                None => json!({ "id": 7, "mcp": mcp }),
            };
            self.exchange(payload).await
        }

        /// Send a payload exactly as given — for a frame the harness cannot build from a grant.
        async fn exchange(&mut self, payload: Value) -> Value {
            let request = Frame {
                kind: Kind::Req,
                id: 7,
                payload,
            };
            self.channel
                .send_frame(&request)
                .await
                .expect("the request goes out");
            let reply = timeout(PATIENCE, self.channel.recv_frame())
                .await
                .expect("the answer timed out")
                .expect("the answer arrives");
            assert_eq!(reply.kind, Kind::Res, "the target answers with a response");
            assert_eq!(reply.id, 7, "the mesh id correlates the answer");
            reply.payload
        }
    }

    /// Start the target's serving task and dial it from the dialer.
    async fn connect(
        dialer: &Device,
        target: &Device,
    ) -> (MeshSession, Channel, JoinHandle<Result<(), MeshError>>) {
        let target_session = target.link.join().await.expect("the target joins the mesh");
        let serving = tokio::spawn(serve(
            target_session.serve_half(),
            target.server.clone(),
            signing().verifying_key(),
            target.peer_id(),
            target.link.route,
        ));
        let mut session = dialer.link.join().await.expect("the dialer joins the mesh");
        let channel = timeout(PATIENCE, session.connect(&target.peer_id(), now_ms()))
            .await
            .expect("the connect timed out")
            .expect("the channel opens");
        (session, channel, serving)
    }

    /// A joined pair on a fresh broker and relay, dialing directly.
    async fn pair(label: &str) -> Pair {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (mut dialer, target) = ordered(
            device(&format!("{label}-a"), &broker, Some(relay)),
            device(&format!("{label}-b"), &broker, Some(relay)),
        );
        dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;

        let (session, channel, serving) = connect(&dialer, &target).await;
        assert!(
            channel.is_direct(),
            "the direct path is the one this fixture must exercise"
        );
        Pair {
            target,
            _session: session,
            channel,
            _dialer: dialer,
            _serving: serving,
        }
    }

    fn state_call(id: u64) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": "state.get", "arguments": {} },
        })
    }

    fn write_call(id: u64, path: &str) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": "files.write",
                "arguments": { "path": path, "content": "must not land" }
            },
        })
    }

    fn signed_by(key: &SigningKey, grant: Grant) -> GrantEnvelope {
        let signature = key.sign(canonical_message(&grant).as_bytes());
        GrantEnvelope {
            grant,
            signature: hex(&signature.to_bytes()),
        }
    }

    fn grant_for(device_id: &str, tools: &[&str], expires_at_ms: u64) -> GrantEnvelope {
        signed_by(
            &signing(),
            Grant {
                device_id: device_id.to_owned(),
                tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
                expires_at_ms,
                allow_destructive: false,
                nonce: String::new(),
                grant_epoch: 0,
            },
        )
    }

    fn audit_lines(config: &Config) -> Vec<Value> {
        match fs::read_to_string(config.data.join("events.jsonl")) {
            Ok(contents) => contents
                .lines()
                .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
                .collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("the audit log is readable: {error}"),
        }
    }

    // ---------------------------------------------------------------------------------------
    // P5-2: the caller-side dial.
    // ---------------------------------------------------------------------------------------

    /// The v1 route the router would have signed, signed by `key`.
    fn route_signed(key: &SigningKey, route_grant: RouteGrantV1) -> RouteGrantEnvelope {
        let signature = key.sign(route_grant.canonical_message().as_bytes());
        RouteGrantEnvelope {
            route_grant,
            signature: hex(&signature.to_bytes()),
        }
    }

    /// A well-formed v1 route from `caller` to `target`, signed by the pinned console key.
    fn route_for(
        caller: &str,
        target: &str,
        candidates: Vec<RouteCandidate>,
    ) -> RouteGrantEnvelope {
        let now = now_ms();
        route_signed(
            &signing(),
            RouteGrantV1 {
                v: 1,
                id: "0123456789abcdef".to_owned(),
                workspace: "ab".repeat(16),
                caller: caller.to_owned(),
                target: target.to_owned(),
                service: ServiceRef::new(
                    UriScheme::Mcp,
                    ServiceName::parse("state.get").expect("a service name"),
                ),
                grant_epoch: 1,
                issued_at_ms: now,
                expires_at_ms: now + 30_000,
                candidates,
            },
        )
    }

    /// A dialer over `device`'s link, with the dial flag set explicitly.
    fn dialer(device: &Device, dial: bool) -> Dialer {
        let mut link = device.link.clone();
        link.dial = dial;
        Dialer::new(link, device.server.revocations().clone())
    }

    /// Start a device's serving session, keeping the task alive for the fixture's lifetime.
    async fn start_serving(device: &Device) -> JoinHandle<Result<(), MeshError>> {
        let session = device.link.join().await.expect("the device joins the mesh");
        tokio::spawn(serve(
            session.serve_half(),
            device.server.clone(),
            signing().verifying_key(),
            device.peer_id(),
            device.link.route,
        ))
    }

    /// Overwrite `target`'s broker row with a UDP address that reads nothing.
    ///
    /// This is the "tampered lookup" the identity pin must survive: the broker is a meeting place
    /// on plaintext HTTP, never an authority for who may be called.
    async fn poison_candidate(broker: &str, target: &Device) -> UdpSocket {
        let dead = UdpSocket::bind("127.0.0.1:0")
            .await
            .expect("a dead UDP port");
        let address = dead.local_addr().expect("the dead address");
        Rendezvous::new(
            target.link.identity.clone(),
            vec![Candidate::new(
                CandidateKind::Udp,
                address.to_string(),
                now_ms(),
            )],
            REGISTRATION_TTL_MS,
        )
        .register(broker)
        .await
        .expect("the dead candidate is registered");
        // The socket is returned and held by the test: a dropped one would free the port for a
        // real listener, and the fixture needs an address that reads nothing.
        dead
    }

    /// A TCP tee in front of `upstream`: every byte the client writes is captured and forwarded.
    ///
    /// The relay is a blind splice, so what a client sends it is the only thing this fixture can
    /// observe; capturing it is how "opaque ciphertext" becomes an assertion rather than a claim.
    async fn tee(upstream: SocketAddr) -> (SocketAddr, Arc<Mutex<Vec<u8>>>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a tee listener");
        let address = listener.local_addr().expect("the tee address");
        let captured: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&captured);
        tokio::spawn(async move {
            loop {
                let Ok((inbound, _)) = listener.accept().await else {
                    return;
                };
                let Ok(outbound) = tokio::net::TcpStream::connect(upstream).await else {
                    return;
                };
                let sink = Arc::clone(&sink);
                tokio::spawn(async move {
                    let (mut read_in, mut write_in) = inbound.into_split();
                    let (mut read_out, mut write_out) = outbound.into_split();
                    let up = tokio::spawn(async move {
                        let mut buf = [0u8; 4096];
                        loop {
                            let n = read_in.read(&mut buf).await.unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            if let Ok(mut captured) = sink.lock() {
                                captured.extend_from_slice(&buf[..n]);
                            }
                            if write_out.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    });
                    let down = tokio::spawn(async move {
                        let mut buf = [0u8; 4096];
                        loop {
                            let n = read_out.read(&mut buf).await.unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            if write_in.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    });
                    let _ = up.await;
                    let _ = down.await;
                });
            }
        });
        (address, captured)
    }

    #[tokio::test]
    async fn a_serving_device_can_also_dial_on_a_second_session_with_the_same_key() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer_device, target) = ordered(
            device("mesh-dial-serve-a", &broker, Some(relay)),
            device("mesh-dial-serve-b", &broker, Some(relay)),
        );
        // This device is already serving on its first session: `serve` borrows it, so a second
        // session with the same identity is the only way it can also dial.
        let _own_serving = start_serving(&dialer_device).await;
        let _target_serving = start_serving(&target).await;

        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
        let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
        let dialed = timeout(
            PATIENCE,
            dialer.dial(
                &route,
                &signing().verifying_key(),
                state_call(201),
                Some(grant),
                "call-201",
            ),
        )
        .await
        .expect("the dial timed out")
        .expect("the second session dials while the first serves");

        assert_eq!(dialed.answer["result"]["id"], 201, "{}", dialed.answer);
        assert!(dialer.has_session(), "the dial opened its own session");
    }

    #[tokio::test]
    async fn a_route_grant_names_the_peer_the_channel_authenticated() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer_device, target) = ordered(
            device("mesh-dial-name-a", &broker, Some(relay)),
            device("mesh-dial-name-b", &broker, Some(relay)),
        );
        let _target_serving = start_serving(&target).await;

        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
        let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
        let dialed = timeout(
            PATIENCE,
            dialer.dial(
                &route,
                &signing().verifying_key(),
                state_call(202),
                Some(grant),
                "call-202",
            ),
        )
        .await
        .expect("the dial timed out")
        .expect("the route dials");

        assert_eq!(
            dialed.peer_id, route.route_grant.target,
            "the channel's authenticated key is the peer the grant names"
        );
        assert_eq!(dialed.peer_id, target.peer_id());
    }

    #[tokio::test]
    async fn a_tampered_broker_lookup_cannot_change_the_target() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer_device, target) = ordered(
            device("mesh-dial-tamper-a", &broker, Some(relay)),
            device("mesh-dial-tamper-b", &broker, Some(relay)),
        );
        let _target_serving = start_serving(&target).await;
        let _dead = poison_candidate(&broker, &target).await;

        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DEAD_PUNCH_TIMEOUT_MS;
        let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
        let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
        let dialed = timeout(
            PATIENCE,
            dialer.dial(
                &route,
                &signing().verifying_key(),
                state_call(203),
                Some(grant),
                "call-203",
            ),
        )
        .await
        .expect("the dial timed out")
        .expect("the relay floor still reaches the peer the grant names");

        assert_eq!(
            dialed.peer_id,
            target.peer_id(),
            "the authenticated key is the grant's target even though the lookup lied"
        );
        assert!(
            !dialed.direct,
            "the lie costs the direct path, never the target"
        );
    }

    #[tokio::test]
    async fn a_wrong_pin_fails_without_fallback() {
        let broker = start_broker().await;
        let dialer_device = device("mesh-dial-pin", &broker, None);
        let other = SigningKey::from_bytes(&[0x77; 32]);
        let now = now_ms();
        let route = route_signed(
            &other,
            RouteGrantV1 {
                v: 1,
                id: "fedcba9876543210".to_owned(),
                workspace: "ab".repeat(16),
                caller: dialer_device.peer_id(),
                target: "11".repeat(32),
                service: ServiceRef::new(
                    UriScheme::Mcp,
                    ServiceName::parse("state.get").expect("a service name"),
                ),
                grant_epoch: 1,
                issued_at_ms: now,
                expires_at_ms: now + 30_000,
                candidates: Vec::new(),
            },
        );

        let mut dialer = dialer(&dialer_device, true);
        let error = dialer
            .dial(
                &route,
                &signing().verifying_key(),
                state_call(204),
                None,
                "call-204",
            )
            .await
            .expect_err("a route signed by an unpinned key is refused");

        assert!(matches!(error, DialError::BadSignature), "{error}");
        assert!(
            !dialer.has_session(),
            "a bad signature is refused before any session or relay fallback"
        );
        assert!(
            audit_lines(&dialer_device.config).is_empty(),
            "a refused route writes no ingress row"
        );
    }

    #[tokio::test]
    async fn with_no_relay_a_direct_failure_is_relay_unavailable() {
        let broker = start_broker().await;
        let (dialer_device, target) = ordered(
            device("mesh-dial-norelay-a", &broker, None),
            device("mesh-dial-norelay-b", &broker, None),
        );
        let _target_serving = start_serving(&target).await;
        let _dead = poison_candidate(&broker, &target).await;

        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DEAD_PUNCH_TIMEOUT_MS;
        let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
        let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
        let error = timeout(
            PATIENCE,
            dialer.dial(
                &route,
                &signing().verifying_key(),
                state_call(205),
                Some(grant),
                "call-205",
            ),
        )
        .await
        .expect("the dial is bounded")
        .expect_err("a failed direct path with no relay floor cannot open");

        assert!(
            matches!(error, DialError::Session(SessionError::RelayUnavailable)),
            "{error}"
        );
    }

    /// A one-shot route is spent by a channel, not by an attempt: a connect that failed opened
    /// nothing, so the same route can be dialed again - and fails for the transport reason, not
    /// because the id was burned on the way.
    #[tokio::test]
    async fn a_failed_connect_does_not_burn_the_route() {
        let broker = start_broker().await;
        let (dialer_device, target) = ordered(
            device("mesh-dial-retry-a", &broker, None),
            device("mesh-dial-retry-b", &broker, None),
        );
        let _target_serving = start_serving(&target).await;
        let _dead = poison_candidate(&broker, &target).await;

        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DEAD_PUNCH_TIMEOUT_MS;
        let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
        let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
        for attempt in 0..2 {
            let error = timeout(
                PATIENCE,
                dialer.dial(
                    &route,
                    &signing().verifying_key(),
                    state_call(206 + attempt),
                    Some(grant.clone()),
                    "call-retry",
                ),
            )
            .await
            .expect("the dial is bounded")
            .expect_err("a failed direct path with no relay floor cannot open");
            assert!(
                matches!(error, DialError::Session(SessionError::RelayUnavailable)),
                "attempt {attempt}: {error}"
            );
        }
    }

    /// The spent-route ledger is bounded by expiry: a route that can no longer pass the expiry
    /// check is forgotten instead of being kept for the process lifetime.
    #[tokio::test]
    async fn a_dialer_forgets_routes_that_expired() {
        let broker = start_broker().await;
        let device = device("mesh-dial-prune", &broker, None);
        let mut dialer = dialer(&device, true);
        let now = now_ms();
        dialer
            .used
            .insert("expired".to_owned(), now.saturating_sub(1));
        dialer.used.insert("live".to_owned(), now + 60_000);

        dialer.forget_expired_routes(now);
        assert_eq!(dialer.used.len(), 1);
        assert!(dialer.used.contains_key("live"));
    }

    #[tokio::test]
    async fn a_relayed_call_carries_opaque_ciphertext() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer_device, mut target) = ordered(
            device("mesh-dial-opaque-a", &broker, Some(relay)),
            device("mesh-dial-opaque-b", &broker, Some(relay)),
        );
        // The tee is a transport in front of the relay, so both ends must name
        // it: a relay set is shared configuration, and a target refuses a relay
        // it does not configure (C2-4).
        let (tee_address, captured) = tee(relay).await;
        target.link.relays = vec![tee_address];
        let _target_serving = start_serving(&target).await;
        let _dead = poison_candidate(&broker, &target).await;

        let mut dialer = dialer(&dialer_device, true);
        dialer.link.relays = vec![tee_address];
        dialer.link.punch_timeout_ms = DEAD_PUNCH_TIMEOUT_MS;
        let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
        let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
        let dialed = timeout(
            PATIENCE,
            dialer.dial(
                &route,
                &signing().verifying_key(),
                state_call(206),
                Some(grant),
                "call-206",
            ),
        )
        .await
        .expect("the relayed dial timed out")
        .expect("the relay floor answers");

        assert!(!dialed.direct, "this fixture must exercise the relay");
        assert_eq!(dialed.answer["result"]["id"], 206);
        let bytes = captured.lock().expect("the capture").clone();
        assert!(
            !bytes.is_empty(),
            "the relay connection carried bytes the fixture saw"
        );
        for marker in [
            b"state.get".as_slice(),
            b"jsonrpc".as_slice(),
            b"mesh.dial".as_slice(),
            b"route_grant".as_slice(),
        ] {
            assert!(
                !bytes.windows(marker.len()).any(|window| window == marker),
                "the relay must never see plaintext {:?}",
                String::from_utf8_lossy(marker)
            );
        }
    }

    #[tokio::test]
    async fn the_caller_writes_an_ingress_row_and_no_authorization_row() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer_device, target) = ordered(
            device("mesh-dial-row-a", &broker, Some(relay)),
            device("mesh-dial-row-b", &broker, Some(relay)),
        );
        let _target_serving = start_serving(&target).await;

        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
        let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
        timeout(
            PATIENCE,
            dialer.dial(
                &route,
                &signing().verifying_key(),
                state_call(207),
                Some(grant),
                "call-207",
            ),
        )
        .await
        .expect("the dial timed out")
        .expect("the route dials");

        let lines = audit_lines(&dialer_device.config);
        assert_eq!(
            lines.len(),
            1,
            "the caller writes one ingress/routing row: {lines:?}"
        );
        assert_eq!(lines[0]["event"], "begin");
        assert_eq!(lines[0]["tool"], "mesh.dial");
        assert_eq!(
            lines[0]["decision"], "defer",
            "the caller decides nothing: authorization is the target's: {lines:?}"
        );
        assert_eq!(
            lines[0]["call"], "call-207",
            "the row shares the request id"
        );
        assert_eq!(lines[0]["peer"], target.peer_id());
        assert_eq!(lines[0]["transport"], "mesh");
    }

    #[tokio::test]
    async fn the_flags_off_path_never_opens_a_second_session() {
        let broker = start_broker().await;
        let dialer_device = device("mesh-dial-off", &broker, None);
        let route = route_for(&dialer_device.peer_id(), &"11".repeat(32), Vec::new());
        let mut dialer = dialer(&dialer_device, false);

        let error = dialer
            .dial(
                &route,
                &signing().verifying_key(),
                state_call(208),
                None,
                "call-208",
            )
            .await
            .expect_err("the flag is off");

        assert!(matches!(error, DialError::Disabled), "{error}");
        assert!(
            !dialer.has_session(),
            "no second session is opened when the flag is off"
        );
        assert!(audit_lines(&dialer_device.config).is_empty());
    }

    #[tokio::test]
    async fn no_inbound_port_is_opened() {
        // The device's one inbound TCP surface is its HTTP port. A dial is outbound, so after it
        // that port must still be free: the caller opened no second door into itself. The port is
        // fixed and outside the ephemeral range so a parallel test's `:0` bind cannot take it
        // between the probe and the assertion.
        const PORT: u16 = 61_337;
        let probe = std::net::TcpListener::bind(("127.0.0.1", PORT))
            .expect("the fixture port is free before the dial");
        drop(probe);

        let broker = start_broker().await;
        let relay = start_relay().await;
        let (mut dialer_device, target) = ordered(
            device("mesh-dial-port-a", &broker, Some(relay)),
            device("mesh-dial-port-b", &broker, Some(relay)),
        );
        // Point the fixture's HTTP port at the probed one: if the dial started the inbound
        // surface, something would listen there.
        dialer_device.config.port = PORT;
        dialer_device.link = MeshLink::from_config(&dialer_device.config)
            .expect("the fixture's facts build a link")
            .expect("the fixture names a broker");
        let _target_serving = start_serving(&target).await;

        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
        let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
        timeout(
            PATIENCE,
            dialer.dial(
                &route,
                &signing().verifying_key(),
                state_call(209),
                Some(grant),
                "call-209",
            ),
        )
        .await
        .expect("the dial timed out")
        .expect("the route dials");

        // The port scan: a connect is refused and the port is bindable again, so nothing the
        // dial did is listening on it.
        assert!(
            std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], PORT)),
                Duration::from_millis(500)
            )
            .is_err(),
            "the dial opened no inbound port on the caller"
        );
        std::net::TcpListener::bind(("127.0.0.1", PORT))
            .expect("nothing holds the caller's HTTP port after a dial");
        assert!(
            dialer.link.bind.ip().is_loopback(),
            "the dial's endpoint binds loopback, never a wildcard: {}",
            dialer.link.bind
        );
    }

    #[test]
    fn no_broker_flag_is_no_mesh_link() {
        let (_dir, config) = device_config("mesh-absent", None, None);
        assert!(
            MeshLink::from_config(&config)
                .expect("an absent mesh is not an error")
                .is_none(),
            "absent flags mean nothing changes"
        );
    }

    /// **THE 1 MiB FRAME CAP HOLDS ON THE DEVICE PATH.** A request whose payload encodes past
    /// [`summrise_mesh::frame::MAX_FRAME_BYTES`] is refused at the caller with the typed oversize
    /// error, before any byte reaches the callee: the callee writes no audit row and the channel
    /// stays usable for the next legal call.
    #[tokio::test]
    async fn one_mesh_frame_over_one_mib_is_refused_before_allocation() {
        let mut pair = pair("mesh-oversize").await;
        let target = pair.target.peer_id();
        let before = audit_lines(&pair.target.config);

        let oversized = json!({
            "id": 7,
            "mcp": state_call(1),
            "grant": grant_for(&target, &["state.get"], now_ms() + 60_000),
            "pad": "x".repeat(summrise_mesh::frame::MAX_FRAME_BYTES),
        });
        let request = Frame {
            kind: Kind::Req,
            id: 7,
            payload: oversized,
        };
        let error = pair
            .channel
            .send_frame(&request)
            .await
            .expect_err("a frame over the cap cannot be written");
        match error {
            SessionError::Frame(summrise_mesh::FrameError::Oversize { max, .. }) => {
                assert_eq!(max, summrise_mesh::frame::MAX_FRAME_BYTES);
            }
            other => panic!("expected the typed oversize refusal, got {other}"),
        }

        assert_eq!(
            audit_lines(&pair.target.config),
            before,
            "a frame the caller could not write never reaches the callee"
        );

        let grant = grant_for(&target, &["state.get"], now_ms() + 60_000);
        let answer = pair.ask(state_call(2), Some(grant)).await;
        assert!(
            answer.get("result").is_some(),
            "the refusal is per frame, not per channel: {answer}"
        );
    }

    #[test]
    fn the_broker_url_must_be_the_plain_http_origin_the_rendezvous_speaks() {
        for broker in [
            "",
            "127.0.0.1:8080",
            "https://broker.example.test",
            "ftp://broker.example.test",
            "http://",
            "http://broker.example.test/path",
        ] {
            let (_dir, config) = device_config("mesh-bad-broker", Some(broker), None);
            let error = MeshLink::from_config(&config)
                .expect_err("a URL the rendezvous cannot use is refused at startup");
            assert!(
                matches!(error, MeshError::BadBroker { .. }),
                "{broker:?} must be a typed refusal: {error}"
            );
        }

        let (_dir, config) = device_config("mesh-good-broker", Some("http://127.0.0.1:8080"), None);
        let link = MeshLink::from_config(&config)
            .expect("a loopback origin is the broker's own shape")
            .expect("the broker flag is present");
        assert_eq!(
            link.brokers[0].origin.to_string().trim_end_matches('/'),
            "http://127.0.0.1:8080",
            "the origin is what the rendezvous client dials; `Uri` spells its empty path as /"
        );
    }

    #[test]
    fn a_bad_pin_is_a_startup_refusal_named_by_its_flag() {
        let (_dir, mut config) = device_config("mesh-bad-pin", Some("http://127.0.0.1:8080"), None);
        config.mesh_broker_pin = Some("not-a-pin".to_owned());
        let error = MeshLink::from_config(&config).expect_err("a bad pin is refused at startup");
        assert!(matches!(error, MeshError::BadPin(_)), "{error}");
        assert!(
            error.to_string().contains(MESH_BROKER_PIN_FLAG),
            "the refusal names the flag: {error}"
        );
    }

    #[test]
    fn a_pin_next_without_a_primary_pin_is_refused() {
        let (_dir, mut config) =
            device_config("mesh-pin-next", Some("http://127.0.0.1:8080"), None);
        config.mesh_broker_pin_next = Some(Identity::generate().public_hex());
        let error = MeshLink::from_config(&config).expect_err("a rotation pin needs a current pin");
        assert!(matches!(error, MeshError::BadPin(_)), "{error}");
        assert!(
            error.to_string().contains(MESH_BROKER_PIN_NEXT_FLAG),
            "the refusal names the flag: {error}"
        );
    }

    #[test]
    fn a_pin_with_a_plaintext_broker_is_refused() {
        let (_dir, mut config) =
            device_config("mesh-pin-http", Some("http://127.0.0.1:8080"), None);
        config.mesh_broker_pin = Some(Identity::generate().public_hex());
        let error = MeshLink::from_config(&config)
            .expect_err("a pin that can never be used is refused, not ignored");
        assert!(matches!(error, MeshError::BadBroker { .. }), "{error}");
    }

    #[test]
    fn an_https_broker_needs_a_pin_and_builds_the_trust() {
        let (_dir, mut config) =
            device_config("mesh-https", Some("https://broker.example.test:8443"), None);
        let error =
            MeshLink::from_config(&config).expect_err("an https broker without a pin is refused");
        assert!(matches!(error, MeshError::BadBroker { .. }), "{error}");

        let pin = Identity::generate().public_hex();
        config.mesh_broker_pin = Some(pin.clone());
        let link = MeshLink::from_config(&config)
            .expect("https with a pin builds")
            .expect("the broker flag is present");
        assert_eq!(link.brokers[0].origin.scheme_str(), Some("https"));
        assert_eq!(
            link.mesh_config().broker_trust.pins().len(),
            1,
            "the link hands the pin to the session instead of dropping it"
        );
        assert_eq!(
            link.mesh_config().broker_trust.pins()[0],
            Identity::public_from_hex(&pin).expect("the pin is a public key")
        );
    }

    #[test]
    fn a_public_plaintext_broker_needs_the_insecure_opt_in() {
        let (_dir, mut config) =
            device_config("mesh-public", Some("http://203.0.113.9:8080"), None);
        let error = MeshLink::from_config(&config)
            .expect_err("plaintext to a public address is refused by default");
        assert!(matches!(error, MeshError::BadBroker { .. }), "{error}");

        config.mesh_broker_allow_insecure = true;
        MeshLink::from_config(&config)
            .expect("the operator's explicit opt-in allows it")
            .expect("the broker flag is present");
    }

    #[test]
    fn pins_without_a_broker_are_refused() {
        let (_dir, mut config) = device_config("mesh-pin-no-broker", None, None);
        config.mesh_broker_pin = Some(Identity::generate().public_hex());
        let error =
            MeshLink::from_config(&config).expect_err("a pin the app never dials is a half-fact");
        assert!(matches!(error, MeshError::PinWithoutBroker), "{error}");
    }

    #[test]
    fn the_relay_address_is_a_socket_address_or_a_typed_refusal() {
        let (_dir, config) = device_config(
            "mesh-bad-relay",
            Some("http://127.0.0.1:8080"),
            Some("not-an-address"),
        );
        let error = MeshLink::from_config(&config).expect_err("a relay address must parse");
        assert!(
            matches!(error, MeshError::BadRelay(_)),
            "the refusal names the flag's fact: {error}"
        );

        let (_dir, config) = device_config(
            "mesh-good-relay",
            Some("http://127.0.0.1:8080"),
            Some("127.0.0.1:9000"),
        );
        let link = MeshLink::from_config(&config)
            .expect("a socket address is the relay's own shape")
            .expect("the broker flag is present");
        assert_eq!(
            link.relays,
            vec!["127.0.0.1:9000".parse().expect("a socket address")]
        );
    }

    #[test]
    fn a_broker_and_relay_list_builds_one_link_with_every_endpoint() {
        let (_dir, config) = device_config(
            "mesh-endpoint-set",
            Some("http://127.0.0.1:8080,http://127.0.0.1:8081"),
            Some("127.0.0.1:9000,127.0.0.1:9001"),
        );
        let link = MeshLink::from_config(&config)
            .expect("the list parses")
            .expect("a broker is present");
        assert_eq!(link.brokers.len(), 2, "both brokers reach the link");
        assert_eq!(link.relays.len(), 2, "both relays reach the link");
        assert_eq!(
            link.mesh_config().brokers.len(),
            2,
            "the link hands the session the whole set"
        );
    }

    #[test]
    fn a_public_plaintext_broker_is_refused_at_startup() {
        let (_dir, config) = device_config("mesh-public-broker", Some("http://8.8.8.8:8080"), None);
        let error = MeshLink::from_config(&config)
            .expect_err("plaintext to the public internet is not the broker's boundary");
        assert!(
            matches!(error, MeshError::BadBroker { .. }),
            "the refusal names the broker flag's fact: {error}"
        );
    }

    #[test]
    fn the_stun_address_is_a_socket_address_or_a_typed_refusal() {
        let (_dir, mut config) =
            device_config("mesh-bad-stun", Some("http://127.0.0.1:8080"), None);
        config.mesh_stun = Some("not-an-address".to_owned());
        let error = MeshLink::from_config(&config).expect_err("a STUN address must parse");
        assert!(
            matches!(error, MeshError::BadStun(_)),
            "the refusal names the flag's fact: {error}"
        );

        config.mesh_stun = Some("203.0.113.10:3478".to_owned());
        let link = MeshLink::from_config(&config)
            .expect("a socket address is the reflector's own shape")
            .expect("the broker flag is present");
        assert_eq!(
            link.stun_server,
            Some("203.0.113.10:3478".parse().expect("a socket address"))
        );
        assert_eq!(
            link.mesh_config().stun_server,
            Some("203.0.113.10:3478".parse().expect("a socket address")),
            "the link hands the reflector to the session"
        );
    }

    #[test]
    fn a_stun_reflector_moves_the_mesh_socket_off_loopback() {
        let (_dir, mut config) =
            device_config("mesh-stun-bind", Some("http://127.0.0.1:8080"), None);
        let loopback_link = MeshLink::from_config(&config)
            .expect("the link builds")
            .expect("the broker flag is present");
        assert_eq!(
            loopback_link.bind,
            "127.0.0.1:0".parse().expect("a loopback address"),
            "without a reflector the mesh keeps the loopback-only posture"
        );

        config.mesh_stun = Some("203.0.113.10:3478".to_owned());
        let stun_link = MeshLink::from_config(&config)
            .expect("the link builds")
            .expect("the broker flag is present");
        assert_eq!(
            stun_link.bind,
            "0.0.0.0:0".parse().expect("a wildcard address"),
            "a reflection is only useful off-host when the socket is not bound to loopback"
        );
    }

    #[test]
    fn the_peer_id_is_the_identity_files_public_key() {
        let (_dir, config) = device_config("mesh-peer-id", Some("http://127.0.0.1:8080"), None);
        let link = MeshLink::from_config(&config)
            .expect("the link builds")
            .expect("the broker flag is present");

        let text = fs::read_to_string(config.data.join(identity::IDENTITY_FILE))
            .expect("joining mints the identity file");
        let seed: [u8; 32] = summrise_mesh::keys::hex_decode(text.trim())
            .expect("the seed decodes")
            .try_into()
            .expect("the seed is 32 bytes");
        assert_eq!(
            link.peer_id(),
            Identity::from_private_bytes(seed).public_hex(),
            "the peer id is the key on disk, which is the name the mesh knows this device by"
        );
    }

    /// A dial handle over a freshly joined session, for slot tests: joining binds and
    /// registers with the broker, but nothing dials a peer.
    async fn joined_handle(label: &str, broker: &str) -> (Device, DialHandle) {
        let device = device(label, broker, None);
        let session = device
            .link
            .join()
            .await
            .expect("the slot-test device joins");
        (device, DialHandle::new(session))
    }

    #[test]
    fn a_new_dial_slot_snapshots_generation_zero_and_no_handle() {
        let (generation, handle) = DialSlot::new().snapshot();
        assert_eq!(generation, 0, "a fresh slot has published nothing");
        assert!(handle.is_none(), "a fresh slot holds no dial handle");
    }

    #[tokio::test]
    async fn a_published_handle_is_visible_through_a_cloned_slot() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        // The lower-keyed device is the target and the higher-keyed publishes, so the
        // publisher is the direct dialer by construction.
        let mut devices = [
            device("mesh-slot-publish-a", &broker, Some(relay)),
            device("mesh-slot-publish-b", &broker, Some(relay)),
        ];
        let target_index = devices
            .iter()
            .enumerate()
            .min_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
            .expect("two devices were created")
            .0;
        let publisher_index = 1 - target_index;
        let target_peer = devices[target_index].peer_id();
        let publisher_peer = devices[publisher_index].peer_id();
        assert!(
            publisher_peer > target_peer,
            "the publisher outranks the target key, so the publisher is the direct dialer"
        );
        let (_serving, seen) = peer_recording_target(&devices[target_index]).await;
        devices[publisher_index].link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let session = devices[publisher_index]
            .link
            .join()
            .await
            .expect("the publisher joins");
        let slot = DialSlot::new();
        let reader = slot.clone();
        slot.publish(1, DialHandle::new(session));
        let (generation, handle) = reader.snapshot();
        assert_eq!(
            generation, 1,
            "a cloned slot sees the generation published through the original"
        );
        let handle = handle.expect("a cloned slot sees the handle published through the original");
        let channel = timeout(PATIENCE, handle.dial(&target_peer, now_ms()))
            .await
            .expect("the cloned-slot dial timed out")
            .expect("the handle seen through the cloned slot dials the target");
        // Keep the channel open until the target's handler has run (see the slot controls).
        wait_for_peer_count(&seen, 1).await;
        assert_eq!(
            seen.lock().expect("the peer record")[0],
            publisher_peer,
            "the handle seen through the cloned slot is the publisher's handle"
        );
        drop(channel);
    }

    #[tokio::test]
    async fn publishing_a_newer_generation_replaces_the_snapshot_handle() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        // The lowest-keyed device is the target, so both publishers outrank it and the
        // direct role (the higher key dials) is decided before any dial, not hoped for.
        let mut devices = [
            device("mesh-slot-gen-a", &broker, Some(relay)),
            device("mesh-slot-gen-b", &broker, Some(relay)),
            device("mesh-slot-gen-c", &broker, Some(relay)),
        ];
        let target_index = devices
            .iter()
            .enumerate()
            .min_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
            .expect("three devices were created")
            .0;
        let publisher_indices: Vec<usize> = (0..devices.len())
            .filter(|index| *index != target_index)
            .collect();
        let target_peer = devices[target_index].peer_id();
        let first_peer = devices[publisher_indices[0]].peer_id();
        let second_peer = devices[publisher_indices[1]].peer_id();
        assert!(
            first_peer != second_peer,
            "the two publishers are two different devices"
        );
        assert!(
            first_peer > target_peer && second_peer > target_peer,
            "both publishers outrank the target key, so each is the direct dialer"
        );
        let (_serving, seen) = peer_recording_target(&devices[target_index]).await;
        let mut handles = Vec::new();
        for index in &publisher_indices {
            devices[*index].link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
            let session = devices[*index]
                .link
                .join()
                .await
                .expect("the publisher joins");
            handles.push(DialHandle::new(session));
        }
        // Controls: each publisher handle reaches the target on its own, so the identity
        // assertion below cannot pass on a dial that never worked in the first place.
        for (handle, peer) in handles
            .iter()
            .zip([first_peer.clone(), second_peer.clone()])
        {
            let channel = timeout(PATIENCE, handle.dial(&target_peer, now_ms()))
                .await
                .expect("the control dial timed out")
                .expect("the control dial reaches the target");
            // Keep the channel open until the target's handler has run: dropping it
            // first closes the connection before the accept side is ever polled.
            let recorded = seen.lock().expect("the peer record").len() + 1;
            wait_for_peer_count(&seen, recorded).await;
            assert_eq!(
                seen.lock().expect("the peer record")[recorded - 1],
                peer,
                "the control dialer is the publisher that dialed"
            );
            drop(channel);
        }
        let mut handles = handles.into_iter();
        let first = handles.next().expect("the first publisher handle");
        let second = handles.next().expect("the second publisher handle");
        let slot = DialSlot::new();
        slot.publish(1, first);
        let (generation, _) = slot.snapshot();
        assert_eq!(generation, 1, "the first publish lands at generation 1");
        slot.publish(2, second);
        let (generation, handle) = slot.snapshot();
        assert_eq!(
            generation, 2,
            "publishing a newer generation replaces the snapshot's generation"
        );
        let handle = handle.expect("the replaced snapshot still carries a dial handle");
        let baseline = seen.lock().expect("the peer record").len();
        let channel = timeout(PATIENCE, handle.dial(&target_peer, now_ms()))
            .await
            .expect("the snapshot dial timed out")
            .expect("the snapshot handle dials the target");
        // Keep the channel open until the target's handler has run (see the controls).
        wait_for_peer_count(&seen, baseline + 1).await;
        drop(channel);
        let recorded = seen.lock().expect("the peer record");
        assert_eq!(
            recorded.len(),
            baseline + 1,
            "the snapshot dial reaches the target exactly once"
        );
        assert_eq!(
            recorded[baseline], second_peer,
            "the snapshot handle is the second publisher's handle"
        );
        assert_ne!(
            recorded[baseline], first_peer,
            "the snapshot handle is not the first publisher's handle"
        );
    }

    /// The reader-side guard in miniature: a snapshot with no handle refuses the dial
    /// before anything reaches the peer; a live handle is dialed as published.
    async fn dial_through_slot(
        slot: &DialSlot,
        target_peer: &str,
    ) -> Option<Result<Channel, SessionError>> {
        match slot.snapshot() {
            (_, Some(handle)) => Some(handle.dial(target_peer, now_ms()).await),
            (_, None) => None,
        }
    }

    #[tokio::test]
    async fn clearing_a_slot_drops_the_handle_but_keeps_the_generation() {
        let broker = start_broker().await;
        let (_first_device, first) = joined_handle("mesh-slot-clear1", &broker).await;
        let (_second_device, second) = joined_handle("mesh-slot-clear2", &broker).await;
        let slot = DialSlot::new();
        let reader = slot.clone();
        slot.publish(1, first);
        let (generation, handle) = slot.snapshot();
        assert_eq!(generation, 1, "the first publish lands at generation 1");
        assert!(handle.is_some(), "the published slot carries a dial handle");
        slot.clear();
        let (generation, handle) = slot.snapshot();
        assert_eq!(generation, 1, "clear keeps the published generation");
        assert!(handle.is_none(), "a cleared slot holds no dial handle");
        let (generation, handle) = reader.snapshot();
        assert_eq!(generation, 1, "clear keeps the published generation");
        assert!(handle.is_none(), "a cleared slot holds no dial handle");
        slot.publish(2, second);
        let (generation, handle) = slot.snapshot();
        assert_eq!(
            generation, 2,
            "the publish after a clear lands at generation 2"
        );
        assert!(
            handle.is_some(),
            "the publish after a clear carries a dial handle"
        );
    }

    #[tokio::test]
    async fn a_cleared_slot_refuses_the_reader_side_dial_without_reaching_the_peer() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        // The lowest-keyed device is the target and the highest-keyed is the publisher:
        // the publisher outranks the target, so it is the direct dialer by construction.
        let mut devices = [
            device("mesh-slot-refuse-a", &broker, Some(relay)),
            device("mesh-slot-refuse-b", &broker, Some(relay)),
            device("mesh-slot-refuse-c", &broker, Some(relay)),
        ];
        let target_index = devices
            .iter()
            .enumerate()
            .min_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
            .expect("three devices were created")
            .0;
        let publisher_index = devices
            .iter()
            .enumerate()
            .max_by(|(_, left), (_, right)| left.peer_id().cmp(&right.peer_id()))
            .expect("three devices were created")
            .0;
        assert_ne!(
            target_index, publisher_index,
            "the target and the publisher are different devices"
        );
        let target_peer = devices[target_index].peer_id();
        let publisher_peer = devices[publisher_index].peer_id();
        assert!(
            publisher_peer > target_peer,
            "the publisher outranks the target key, so the publisher is the direct dialer"
        );
        let (_serving, seen) = peer_recording_target(&devices[target_index]).await;
        devices[publisher_index].link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let session = devices[publisher_index]
            .link
            .join()
            .await
            .expect("the publisher joins");
        let slot = DialSlot::new();
        slot.publish(1, DialHandle::new(session));
        // Control: while the slot holds a live handle the reader guard dials through,
        // and the target records the publisher as the dialer.
        let channel = timeout(PATIENCE, dial_through_slot(&slot, &target_peer))
            .await
            .expect("the control dial timed out")
            .expect("the live slot passes a handle to the reader guard")
            .expect("the control dial reaches the target");
        // Keep the channel open until the target's handler has run: dropping it
        // first closes the connection before the accept side is ever polled.
        wait_for_peer_count(&seen, 1).await;
        assert_eq!(
            seen.lock().expect("the peer record")[0],
            publisher_peer,
            "the control dialer is the publisher device"
        );
        drop(channel);
        let baseline = seen.lock().expect("the peer record").len();
        slot.clear();
        let refused = dial_through_slot(&slot, &target_peer).await;
        assert!(
            refused.is_none(),
            "a cleared slot refuses the reader-side dial"
        );
        assert_eq!(
            seen.lock().expect("the peer record").len(),
            baseline,
            "no dial reaches the peer after the slot is cleared"
        );
    }

    #[tokio::test]
    async fn a_build_with_no_pinned_console_key_serves_no_mesh() {
        // The placeholder build is the one CI compiles. It must refuse to arm a link whose frames
        // it could not verify; a build that pins a key skips this test's premise.
        if console::pinned_console_key().is_ok() {
            return;
        }
        let broker = start_broker().await;
        let target = device("mesh-no-key", &broker, None);

        let slot = DialSlot::new();
        let reader = slot.clone();
        let handle = spawn(target.link.clone(), target.server.clone(), slot);
        let _ = timeout(Duration::from_secs(1), handle)
            .await
            .expect("a placeholder build starts no link and never retries one");
        let (generation, dial_handle) = reader.snapshot();
        assert_eq!(
            generation, 0,
            "a disabled mesh build publishes no generation into its slot"
        );
        assert!(
            dial_handle.is_none(),
            "a disabled mesh build holds no dial handle in its slot"
        );
    }

    #[tokio::test]
    async fn a_granted_state_get_over_the_mesh_answers_the_device_document() {
        let mut pair = pair("mesh-granted").await;
        let caller = pair._dialer.peer_id();
        let grant = grant_for(&pair.target.peer_id(), &["state.get"], now_ms() + 60_000);

        let reply = pair.ask(state_call(101), Some(grant)).await;

        assert_eq!(reply["id"], 7, "the payload id is echoed: {reply}");
        assert_eq!(reply["result"]["id"], 101, "{reply}");
        assert!(
            reply["result"]["result"]["isError"] != true,
            "the granted read succeeds: {reply}"
        );
        let document: Value = serde_json::from_str(
            reply["result"]["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("state.get answers text: {reply}")),
        )
        .expect("state.get answers one JSON document");
        assert_eq!(
            document["state"]["install"]["dir"],
            pair.target.config.install.display().to_string(),
            "the peer reads the same document /api/state answers: {document}"
        );
        assert_eq!(document["health"]["status"], "ok", "{document}");

        let lines = audit_lines(&pair.target.config);
        assert_eq!(lines.len(), 2, "one call is a begin and an end: {lines:?}");
        assert_eq!(lines[0]["event"], "begin");
        assert_eq!(lines[0]["tool"], "state.get");
        assert_eq!(lines[0]["decision"], "allow");
        assert_eq!(
            lines[0]["transport"], "mesh",
            "a mesh call is not a loopback one: {lines:?}"
        );
        assert_eq!(
            lines[0]["peer"], caller,
            "the begin line names the channel's pinned public key: {lines:?}"
        );
        assert_eq!(lines[1]["event"], "end");
        assert_eq!(lines[1]["ok"], true);
        assert_eq!(lines[1]["transport"], "mesh");
        assert_eq!(
            lines[1]["peer"], caller,
            "the end line names the same caller as its begin: {lines:?}"
        );
    }

    #[tokio::test]
    async fn a_mesh_frame_trace_reaches_the_callee_audit_row() {
        let mut pair = pair("mesh-trace").await;
        let grant = grant_for(&pair.target.peer_id(), &["state.get"], now_ms() + 60_000);
        // The entry's request id: the join key between its ingress row and this device's pair.
        let trace = "0123456789abcdef0123456789abcdef";

        let reply = pair
            .exchange(json!({
                "id": 7,
                "mcp": state_call(201),
                "grant": grant,
                "trace": trace,
            }))
            .await;

        assert!(
            reply["result"]["result"]["isError"] != true,
            "the granted read runs: {reply}"
        );
        let lines = audit_lines(&pair.target.config);
        assert_eq!(lines.len(), 2, "one call is a begin and an end: {lines:?}");
        assert_eq!(
            lines[0]["call"], trace,
            "the begin row carries the frame's trace, not one this device minted: {lines:?}"
        );
    }

    #[tokio::test]
    async fn a_mesh_frame_with_no_grant_is_refused_and_audited_deny() {
        let mut pair = pair("mesh-no-grant").await;
        let caller = pair._dialer.peer_id();

        let reply = pair.ask(state_call(102), None).await;

        assert_eq!(reply["id"], 7);
        assert_eq!(
            reply["error"]["error"]["code"], -32001,
            "a frame with no grant is refused before it runs: {reply}"
        );
        assert!(
            reply["error"]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("no console grant")),
            "{reply}"
        );
        let lines = audit_lines(&pair.target.config);
        assert_eq!(lines[0]["decision"], "deny");
        assert_eq!(lines[0]["tool"], "state.get");
        assert_eq!(lines[0]["transport"], "mesh");
        assert_eq!(
            lines[0]["peer"], caller,
            "a refused mesh call still names the peer that sent it: {lines:?}"
        );
        assert_eq!(lines[1]["ok"], false);
        assert_eq!(lines[1]["error_kind"], "no_grant");
        assert_eq!(
            lines[1]["peer"], caller,
            "the refusal's end line names the same peer: {lines:?}"
        );
    }

    /// A token scope has no signature: the console's authenticated channel is the only thing that
    /// can stand behind one. A mesh peer is authenticated as a peer, not as the console, so a scope
    /// it writes for itself must never be admitted — that would let any peer run any tool here,
    /// destructive ones included, with `scopes: ["*"]` and `allow_destructive: true`.
    #[tokio::test]
    async fn a_mesh_peer_cannot_authorize_itself_with_a_token_scope() {
        let mut pair = pair("mesh-token-scope").await;
        let caller = pair._dialer.peer_id();

        let payload = json!({
            "id": 7,
            "token": {
                "token_id": "made-up",
                "device_id": pair.target.peer_id(),
                "scopes": ["*"],
                "allow_destructive": true,
                "expires_at_ms": null,
            },
            "mcp": state_call(104),
        });
        let reply = pair.exchange(payload).await;

        assert_eq!(
            reply["error"]["error"]["code"], -32001,
            "a self-written scope is a refusal, not a call: {reply}"
        );
        let lines = audit_lines(&pair.target.config);
        assert_eq!(lines[0]["decision"], "deny", "{lines:?}");
        assert_eq!(lines[0]["transport"], "mesh");
        assert_eq!(lines[0]["peer"], caller);
        assert_eq!(lines[1]["ok"], false);
        assert_eq!(lines[1]["error_kind"], "no_grant");
    }

    #[tokio::test]
    async fn a_mesh_grant_signed_by_another_key_is_refused_and_audited_deny() {
        let mut pair = pair("mesh-foreign-key").await;
        let other = SigningKey::from_bytes(&[0x77; 32]);
        let grant = signed_by(
            &other,
            Grant {
                device_id: pair.target.peer_id(),
                tools: vec!["state.get".to_owned()],
                expires_at_ms: now_ms() + 60_000,
                allow_destructive: false,
                nonce: String::new(),
                grant_epoch: 0,
            },
        );

        let reply = pair.ask(state_call(103), Some(grant)).await;

        assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
        assert!(
            reply["error"]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("signature")),
            "the refusal names the signature: {reply}"
        );
        let lines = audit_lines(&pair.target.config);
        assert_eq!(lines[0]["decision"], "deny");
        assert_eq!(lines[0]["transport"], "mesh");
        assert_eq!(lines[1]["error_kind"], "bad_grant");
    }

    #[tokio::test]
    async fn a_mesh_expired_grant_is_refused_and_audited_deny() {
        let mut pair = pair("mesh-expired").await;
        let grant = grant_for(
            &pair.target.peer_id(),
            &["state.get"],
            (now_ms() - 600_000) as u64,
        );

        let reply = pair.ask(state_call(104), Some(grant)).await;

        assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
        assert!(
            reply["error"]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("expired")),
            "{reply}"
        );
        let lines = audit_lines(&pair.target.config);
        assert_eq!(lines[0]["decision"], "deny");
        assert_eq!(lines[0]["transport"], "mesh");
        assert_eq!(lines[1]["error_kind"], "grant_expired");
    }

    #[tokio::test]
    async fn a_mesh_tool_outside_the_grant_never_reaches_the_capability() {
        let mut pair = pair("mesh-outside").await;
        let grant = grant_for(&pair.target.peer_id(), &["files.read"], now_ms() + 60_000);

        let reply = pair.ask(write_call(105, "denied.txt"), Some(grant)).await;

        assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
        assert!(
            !pair.target.config.files_root.join("denied.txt").exists(),
            "a tool outside the grant must not reach the capability"
        );
        let lines = audit_lines(&pair.target.config);
        assert_eq!(lines[0]["decision"], "deny");
        assert_eq!(lines[0]["tool"], "files.write");
        assert_eq!(lines[0]["transport"], "mesh");
        assert_eq!(lines[1]["error_kind"], "tool_not_covered");
    }

    /// **A MESH PEER IS A CLIENT CREDENTIAL, SO ITS WORK IS SESSION-BOUND (round 27).** Without a
    /// transaction the gate refuses before the capability can read anything — and the fix it names
    /// is the client's: create a session, begin inside it, pass `txn` on a call that names none.
    #[tokio::test]
    async fn a_mesh_required_call_without_a_transaction_is_refused_before_the_capability() {
        let mut pair = pair("mesh-txn-required").await;
        let grant = grant_for(&pair.target.peer_id(), &["plugins.logs"], now_ms() + 60_000);

        let reply = pair
            .ask(
                json!({
                    "jsonrpc": "2.0",
                    "id": 107,
                    "method": "tools/call",
                    "params": { "name": "plugins.logs", "arguments": { "namespace": "hello" } },
                }),
                Some(grant),
            )
            .await;

        assert_eq!(reply["result"]["result"]["isError"], true, "{reply}");
        let sentence = reply["result"]["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        for fix in [
            "session_required",
            "terminal.create",
            "txn.begin {session, purpose}",
        ] {
            assert!(
                sentence.contains(fix),
                "the mesh refusal names {fix:?}: {sentence}"
            );
        }
        assert!(
            !sentence.contains("txn.begin {purpose}"),
            "a peer is not offered the machine's form: {sentence}"
        );
        let lines = audit_lines(&pair.target.config);
        assert_eq!(lines[0]["decision"], "deny", "{lines:?}");
        assert_eq!(lines[0]["tool"], "plugins.logs");
        assert!(
            lines[0]["txn"].is_null(),
            "no transaction was resolved: {lines:?}"
        );
        assert_eq!(lines[1]["error_kind"], "session_required", "{lines:?}");
    }

    #[tokio::test]
    async fn a_dead_direct_candidate_falls_back_to_the_relay_and_still_answers() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (mut dialer, target) = ordered(
            device("mesh-relay-a", &broker, Some(relay)),
            device("mesh-relay-b", &broker, Some(relay)),
        );
        dialer.link.punch_timeout_ms = DEAD_PUNCH_TIMEOUT_MS;

        let target_session = target.link.join().await.expect("the target joins the mesh");
        let _serving = tokio::spawn(serve(
            target_session.serve_half(),
            target.server.clone(),
            signing().verifying_key(),
            target.peer_id(),
            target.link.route,
        ));

        // The target still answers on its bound address, but the candidate it publishes is a UDP
        // socket that reads nothing: the dialer's QUIC handshake can never complete, so the punch
        // must time out and the path must fall to the relay floor.
        let dead = UdpSocket::bind("127.0.0.1:0")
            .await
            .expect("a dead UDP port");
        Rendezvous::new(
            target.link.identity.clone(),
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

        let mut session = dialer.link.join().await.expect("the dialer joins the mesh");
        let mut channel = timeout(PATIENCE, session.connect(&target.peer_id(), now_ms()))
            .await
            .expect("the connect timed out")
            .expect("the relay channel opens");
        assert!(
            !channel.is_direct(),
            "the dead candidate must force the relay, not a lucky direct handshake"
        );
        assert_eq!(session.path(), PathState::Relayed);

        let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
        let request = Frame {
            kind: Kind::Req,
            id: 11,
            payload: json!({ "id": 106, "mcp": state_call(106), "grant": grant }),
        };
        channel
            .send_frame(&request)
            .await
            .expect("the request goes out over the relay");
        let reply = timeout(PATIENCE, channel.recv_frame())
            .await
            .expect("the relayed answer timed out")
            .expect("the relayed answer arrives");
        assert_eq!(reply.id, 11);
        assert_eq!(reply.payload["id"], 106);
        assert_eq!(
            reply.payload["result"]["id"], 106,
            "the call runs over the relay floor too: {}",
            reply.payload
        );

        let lines = audit_lines(&target.config);
        assert_eq!(lines[0]["decision"], "allow");
        assert_eq!(lines[0]["transport"], "mesh");
    }

    // ---------------------------------------------------------------------------------------
    // P5-3: the callee binds the route inside the one admission pass.
    // ---------------------------------------------------------------------------------------

    /// A well-formed v1 route with an explicit epoch, signed by the pinned console key.
    fn route_with_epoch(caller: &str, target: &str, grant_epoch: u64) -> RouteGrantEnvelope {
        let now = now_ms();
        route_signed(
            &signing(),
            RouteGrantV1 {
                v: 1,
                id: "fedcba9876543210".to_owned(),
                workspace: "ab".repeat(16),
                caller: caller.to_owned(),
                target: target.to_owned(),
                service: ServiceRef::new(
                    UriScheme::Mcp,
                    ServiceName::parse("state.get").expect("a service name"),
                ),
                grant_epoch,
                issued_at_ms: now,
                expires_at_ms: now + 30_000,
                // A route with nothing to dial is refused by the wire reader; the callee binds
                // the route but never dials its candidates.
                candidates: vec![RouteCandidate::new(RouteCandidateKind::Tcp, "127.0.0.1:9")
                    .expect("a loopback candidate")],
            },
        )
    }

    /// Drive the callee's `answer` with an explicit route door, as `handle_channel` builds one.
    async fn answer_routed(
        device: &Device,
        device_id: &str,
        caller: &str,
        payload: Value,
        route: Option<(&RouteGrantEnvelope, Option<crate::node::WorkspacePin>)>,
    ) -> Option<Value> {
        let (route, pin) = match route {
            Some((route, pin)) => (Some(route), pin),
            None => (None, None),
        };
        let value = route.map(|route| serde_json::to_value(route).expect("the route serializes"));
        let door = value.as_ref().map(|value| crate::remote::RouteDoor {
            route: value,
            peer: caller,
            pin,
        });
        answer(
            &device.server,
            &signing().verifying_key(),
            device_id,
            caller,
            &payload,
            door.as_ref(),
            None,
        )
        .await
    }

    #[tokio::test]
    async fn a_valid_route_and_grant_yield_exactly_one_authorize_and_one_audit_pair() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer_device, mut target) = ordered(
            device("mesh-route-valid-a", &broker, Some(relay)),
            device("mesh-route-valid-b", &broker, Some(relay)),
        );
        target.link.route = true;
        let _target_serving = start_serving(&target).await;

        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        // The highest epoch: other tests move the process-wide pin and this fixture must never be
        // stale because of them. The floor itself is tested with an explicit pin.
        let route = route_with_epoch(&dialer_device.peer_id(), &target.peer_id(), u64::MAX);
        let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
        crate::mcp::reset_authorize_calls();
        let dialed = timeout(
            PATIENCE,
            dialer.dial(
                &route,
                &signing().verifying_key(),
                state_call(301),
                Some(grant),
                "call-301",
            ),
        )
        .await
        .expect("the dial timed out")
        .expect("a valid route and grant reach the target");
        assert_eq!(dialed.answer["result"]["id"], 301, "{}", dialed.answer);

        assert_eq!(
            crate::mcp::authorize_calls(),
            1,
            "one authorize for one call"
        );
        let lines = audit_lines(&target.config);
        assert_eq!(lines.len(), 2, "one begin and one end: {lines:?}");
        assert_eq!(lines[0]["event"], "begin");
        assert_eq!(lines[0]["decision"], "allow");
        assert_eq!(lines[0]["transport"], "mesh");
        assert_eq!(lines[1]["event"], "end");
        assert_eq!(lines[1]["ok"], true);
    }

    #[tokio::test]
    async fn a_stale_epoch_refusal_writes_one_row_and_no_tool_run() {
        let device = device("mesh-route-stale", "http://127.0.0.1:1", None);
        let device_id = "ab".repeat(32);
        let caller = "cd".repeat(32);
        let route = route_with_epoch(&caller, &device_id, 1);
        let grant = grant_for(&device_id, &["state.get"], now_ms() + 60_000);
        let payload = json!({
            "id": 7,
            "mcp": state_call(302),
            "grant": grant,
            "route": serde_json::to_value(&route).expect("the route serializes"),
        });
        let pin = crate::node::WorkspacePin::from_credential(&"ab".repeat(16), 3);

        crate::mcp::reset_authorize_calls();
        let reply = answer_routed(
            &device,
            &device_id,
            &caller,
            payload,
            Some((&route, Some(pin))),
        )
        .await
        .expect("a refused call is still answered");
        assert_eq!(reply["error"]["error"]["code"], -32001, "{reply}");
        assert_eq!(
            crate::mcp::authorize_calls(),
            0,
            "the route refusal is before any authorization"
        );
        let lines = audit_lines(&device.config);
        assert_eq!(lines.len(), 2, "one refusal pair: {lines:?}");
        assert_eq!(lines[0]["event"], "begin");
        assert_eq!(lines[0]["decision"], "deny");
        assert_eq!(lines[1]["event"], "end");
        assert_eq!(lines[1]["error_kind"], "stale_epoch");
        assert!(
            lines.iter().all(|line| line["decision"] != "allow"),
            "no tool run was authorized"
        );
    }

    #[tokio::test]
    async fn a_terminal_follow_over_mesh_still_authorizes_one_terminal_read() {
        // The mesh door answers MCP calls only: a follow's `subscribe` is the console channel's,
        // so the read the follow performs is the `terminal.read` this frame carries.
        let device = device("mesh-route-terminal", "http://127.0.0.1:1", None);
        let device_id = "ab".repeat(32);
        let caller = "cd".repeat(32);
        let route = route_with_epoch(&caller, &device_id, 1);
        let grant = grant_for(&device_id, &["terminal.read"], now_ms() + 60_000);
        let read = json!({
            "jsonrpc": "2.0",
            "id": 303,
            "method": "tools/call",
            "params": { "name": "terminal.read", "arguments": { "id": "not-a-session" } },
        });
        let payload = json!({
            "id": 7,
            "mcp": read,
            "grant": grant,
            "route": serde_json::to_value(&route).expect("the route serializes"),
        });

        crate::mcp::reset_authorize_calls();
        let reply = answer_routed(&device, &device_id, &caller, payload, Some((&route, None)))
            .await
            .expect("the read is answered");
        assert_eq!(
            crate::mcp::authorize_calls(),
            1,
            "one terminal read, one authorize"
        );
        let lines = audit_lines(&device.config);
        assert_eq!(lines.len(), 2, "one pair: {lines:?}");
        assert_eq!(lines[0]["tool"], "terminal.read");
        assert_eq!(lines[1]["event"], "end");
        // The read cleared the one authorization; the refusal that follows is the transaction
        // gate (the mesh call rode no session), never a second authorization.
        assert_eq!(lines[1]["error_kind"], "session_required", "{reply}");
    }

    #[tokio::test]
    async fn the_route_member_is_ignored_when_the_flag_is_off() {
        // With the flag off `handle_channel` passes no route door, so a frame that carries one is
        // admitted exactly as a legacy frame: here the grant is the authority.
        let device = device("mesh-route-off", "http://127.0.0.1:1", None);
        let device_id = "ab".repeat(32);
        let caller = "cd".repeat(32);
        // A route for another caller would be refused if it were read.
        let route = route_with_epoch(&"ef".repeat(32), &device_id, 1);
        let grant = grant_for(&device_id, &["state.get"], now_ms() + 60_000);
        let payload = json!({
            "id": 7,
            "mcp": state_call(304),
            "grant": grant,
            "route": serde_json::to_value(&route).expect("the route serializes"),
        });

        let reply = answer_routed(&device, &device_id, &caller, payload, None)
            .await
            .expect("the call runs");
        assert_eq!(reply["result"]["id"], 304, "{reply}");
        assert_eq!(audit_lines(&device.config).len(), 2);
    }

    // ---------------------------------------------------------------------------------------
    // P5-5: the browser entry's principal dial.
    // ---------------------------------------------------------------------------------------

    const PRINCIPAL_HOLDER_SEED: [u8; 32] = [0x66; 32];

    /// A root-signed principal credential bound to `request`, for `target`'s MCP door.
    ///
    /// The root is [`signing`], the key this fixture's mesh doors pin, so the callee's one
    /// admission pass verifies it exactly as it verifies a console-minted one.
    fn principal_for(target: &str, request: &Value) -> summrise_protocol::PrincipalCredential {
        use summrise_protocol::{
            AssertionEnvelope, Audience, HolderProof, Policy, PrincipalAssertion,
            PrincipalCredential, ProofEnvelope, Role, ASSERTION_VERSION, PROOF_VERSION,
        };
        let root = signing();
        let holder = SigningKey::from_bytes(&PRINCIPAL_HOLDER_SEED);
        let now = now_ms();
        let claims = PrincipalAssertion {
            v: ASSERTION_VERSION,
            workspace: "ab".repeat(16),
            principal: "00".repeat(16),
            role: Role::Operator,
            services: None,
            grant_epoch: 1,
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms: now + 60_000,
            audience: Audience::Device(target.to_owned()),
            policy: Policy::Open,
            holder: hex(holder.verifying_key().as_bytes()),
            allow_destructive: false,
            nonce: "aa".repeat(16),
        };
        let root_sig = hex(&root.sign(claims.canonical_message().as_bytes()).to_bytes());
        let mut proof = HolderProof {
            v: PROOF_VERSION,
            assertion_hash: String::new(),
            nonce: "bb".repeat(16),
            issued_at_ms: now,
            target: format!("mcp:{target}"),
            request_hash: crate::principal::RequestBinding::Mcp(request).hash(),
        };
        proof.assertion_hash = crate::principal::assertion_hash(&claims, &root_sig);
        let holder_sig = hex(&holder.sign(proof.canonical_message().as_bytes()).to_bytes());
        PrincipalCredential {
            assertion: AssertionEnvelope {
                assertion: claims,
                signature: root_sig,
            },
            proof: ProofEnvelope {
                proof,
                signature: holder_sig,
            },
        }
    }

    /// A target that records the peer id of every dialer it accepts, then answers.
    ///
    /// `recording_target` discards the peer; identity assertions need the dialer's own
    /// id, and the record's length is the accepted-connection count.
    async fn peer_recording_target(
        device: &Device,
    ) -> (JoinHandle<Result<(), MeshError>>, Arc<Mutex<Vec<String>>>) {
        let session = device.link.join().await.expect("the target joins the mesh");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let serving = tokio::spawn(async move {
            session
                .serve(HANDSHAKE_TIMEOUT, move |peer, mut channel| {
                    let sink = Arc::clone(&sink);
                    async move {
                        sink.lock().expect("the peer record").push(peer);
                        while let Ok(frame) = channel.recv_frame().await {
                            if frame.kind != Kind::Req {
                                continue;
                            }
                            let response = Frame {
                                kind: Kind::Res,
                                id: frame.id,
                                payload: json!({ "id": frame.id, "result": { "ok": true } }),
                            };
                            if channel.send_frame(&response).await.is_err() {
                                return;
                            }
                        }
                    }
                })
                .await
                .map_err(MeshError::Session)
        });
        (serving, seen)
    }

    /// Wait until the peer record holds at least `expected` dialers, within `PATIENCE`.
    async fn wait_for_peer_count(seen: &Arc<Mutex<Vec<String>>>, expected: usize) {
        let deadline = std::time::Instant::now() + PATIENCE;
        loop {
            if seen.lock().expect("the peer record").len() >= expected {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the target records {expected} dialer(s) in time"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// A target that records every request payload and answers a fixed success.
    ///
    /// It runs no admission: the dial's own checks and the frame it sends are what the test reads.
    async fn recording_target(
        device: &Device,
    ) -> (JoinHandle<Result<(), MeshError>>, Arc<Mutex<Vec<Value>>>) {
        let session = device.link.join().await.expect("the target joins the mesh");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let serving = tokio::spawn(async move {
            session
                .serve(HANDSHAKE_TIMEOUT, move |_peer, mut channel| {
                    let sink = Arc::clone(&sink);
                    async move {
                        while let Ok(frame) = channel.recv_frame().await {
                            if frame.kind != Kind::Req {
                                continue;
                            }
                            sink.lock()
                                .expect("the frame record")
                                .push(frame.payload.clone());
                            let response = Frame {
                                kind: Kind::Res,
                                id: frame.id,
                                payload: json!({ "id": frame.id, "result": { "ok": true } }),
                            };
                            if channel.send_frame(&response).await.is_err() {
                                return;
                            }
                        }
                    }
                })
                .await
                .map_err(MeshError::Session)
        });
        (serving, seen)
    }

    /// A dialer joined to `target` with the flags this fixture needs, plus its recorded frames.
    async fn principal_dial_setup(
        label: &str,
    ) -> (
        Device,
        Device,
        Dialer,
        RouteGrantEnvelope,
        JoinHandle<Result<(), MeshError>>,
        Arc<Mutex<Vec<Value>>>,
    ) {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer_device, target) = ordered(
            device(&format!("{label}-a"), &broker, Some(relay)),
            device(&format!("{label}-b"), &broker, Some(relay)),
        );
        let (serving, seen) = recording_target(&target).await;
        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
        (dialer_device, target, dialer, route, serving, seen)
    }

    #[tokio::test]
    async fn a_principal_dial_sends_the_principal_member_and_one_ingress_row() {
        let (dialer_device, target, mut dialer, route, serving, seen) =
            principal_dial_setup("mesh-principal").await;

        let request = state_call(401);
        let principal = principal_for(&target.peer_id(), &request);
        let dialed = timeout(
            PATIENCE,
            dialer.dial_principal(
                &route,
                &signing().verifying_key(),
                request,
                principal,
                "call-401",
            ),
        )
        .await
        .expect("the dial timed out")
        .expect("a principal dial reaches the target");

        assert_eq!(dialed.answer["result"]["ok"], true, "{}", dialed.answer);
        let frames = seen.lock().expect("the frame record");
        assert_eq!(frames.len(), 1, "one frame: {frames:?}");
        assert!(
            frames[0].get("grant").is_none(),
            "a principal dial sends no grant"
        );
        assert!(
            frames[0].get("principal").is_some(),
            "the principal travels"
        );
        assert_eq!(frames[0]["mcp"]["id"], 401);

        // One ingress/routing row at the caller, keyed by the shared call id; no authorization row.
        let lines = audit_lines(&dialer_device.config);
        assert_eq!(lines.len(), 1, "one caller row: {lines:?}");
        assert_eq!(lines[0]["event"], "begin");
        assert_eq!(lines[0]["tool"], "mesh.dial");
        assert_eq!(lines[0]["decision"], "defer");
        assert_eq!(lines[0]["transport"], "mesh");
        assert_eq!(lines[0]["peer"], target.peer_id());
        assert_eq!(lines[0]["call"], "call-401");
        serving.abort();
    }

    #[tokio::test]
    async fn a_reused_route_is_refused_before_a_second_principal_dial() {
        let (dialer_device, target, mut dialer, route, serving, _seen) =
            principal_dial_setup("mesh-principal-reuse").await;
        let key = signing().verifying_key();

        let first = state_call(402);
        dialer
            .dial_principal(
                &route,
                &key,
                first.clone(),
                principal_for(&target.peer_id(), &first),
                "call-402",
            )
            .await
            .expect("the first dial");
        let second = state_call(403);
        let reused = dialer
            .dial_principal(
                &route,
                &key,
                second.clone(),
                principal_for(&target.peer_id(), &second),
                "call-403",
            )
            .await;
        assert!(
            matches!(reused, Err(DialError::Reused)),
            "a route is one-shot: {reused:?}"
        );
        assert_eq!(
            audit_lines(&dialer_device.config).len(),
            1,
            "a refused dial writes no second row"
        );
        serving.abort();
    }

    #[tokio::test]
    async fn a_route_and_a_principal_yield_exactly_one_authorize_and_one_audit_pair() {
        let device = device("mesh-route-principal", "http://127.0.0.1:1", None);
        let device_id = "ab".repeat(32);
        let caller = "cd".repeat(32);
        let pin = crate::node::WorkspacePin::from_credential(&"ab".repeat(16), 1);
        let request = state_call(404);
        let route = route_with_epoch(&caller, &device_id, 1);
        let route_value = serde_json::to_value(&route).expect("the route serializes");
        let route_door = crate::remote::RouteDoor {
            route: &route_value,
            peer: &caller,
            pin: Some(pin.clone()),
        };
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{device_id}");
        let principal_door = remote::PrincipalDoor {
            target: &target,
            pin: Some(pin),
            replay: &replay,
            root_key: Some(signing().verifying_key()),
        };
        let payload = json!({
            "id": 7,
            "mcp": request.clone(),
            "principal": principal_for(&device_id, &request),
            "route": route_value,
        });

        crate::mcp::reset_authorize_calls();
        let reply = answer(
            &device.server,
            &signing().verifying_key(),
            &device_id,
            &caller,
            &payload,
            Some(&route_door),
            Some(&principal_door),
        )
        .await
        .expect("the call is answered");
        assert_eq!(reply["result"]["id"], 404, "{reply}");
        assert_eq!(
            crate::mcp::authorize_calls(),
            1,
            "one authorize for one call"
        );
        let lines = audit_lines(&device.config);
        assert_eq!(lines.len(), 2, "one begin and one end: {lines:?}");
        assert_eq!(lines[0]["event"], "begin");
        assert_eq!(lines[0]["decision"], "allow");
        assert_eq!(lines[1]["event"], "end");
        assert_eq!(lines[1]["ok"], true);
    }

    /// E2E over the shipped halves: two devices that are both serving dial each other in turn,
    /// each time on a signed one-shot route, and each callee's audit holds exactly one
    /// begin/end pair for the call - same audit id, the trace the begin names minted from that
    /// id, and the authenticated peer both halves carry. The single-direction cases above pin
    /// each half alone (a serving device second-session dial, one route dial, one audit pair);
    /// this pins the two directions composed: both serving at once, both dialing, and neither
    /// callee nor caller record bleeding into the other direction's pair.
    #[tokio::test]
    async fn two_serving_devices_dial_each_other_and_each_callee_audits_one_traced_pair() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (a, b) = ordered(
            device("mesh-e2e-mutual-a", &broker, Some(relay)),
            device("mesh-e2e-mutual-b", &broker, Some(relay)),
        );
        // Both devices serve, with the route door on: each direction's callee checks the route
        // the caller's dialer already checked.
        let mut a = a;
        let mut b = b;
        a.link.route = true;
        b.link.route = true;
        let _a_serving = start_serving(&a).await;
        let _b_serving = start_serving(&b).await;

        // The callee's pair for one `state.get` call from `caller_peer`, and nothing else: one
        // begin and its end, sharing the audit id the begin's trace (`call`) is minted from,
        // both naming the authenticated caller peer over the mesh transport.
        fn callee_pair(device: &Device, caller_peer: &str) -> (u64, String) {
            // The `end` line carries no tool name - the pair is joined on its audit id, which is
            // what a reader of this log does for every call.
            let all = audit_lines(&device.config);
            let begins: Vec<Value> = all
                .iter()
                .filter(|line| line["event"] == "begin" && line["tool"] == "state.get")
                .cloned()
                .collect();
            assert_eq!(begins.len(), 1, "one state.get begin: {all:?}");
            let ends: Vec<Value> = all
                .iter()
                .filter(|line| line["event"] == "end" && line["id"] == begins[0]["id"])
                .cloned()
                .collect();
            assert_eq!(ends.len(), 1, "one end for that begin: {all:?}");
            let lines = [begins[0].clone(), ends[0].clone()];
            assert_eq!(lines[0]["decision"], "allow");
            assert_eq!(lines[1]["ok"], true);
            assert_eq!(
                lines[0]["id"], lines[1]["id"],
                "the pair shares one audit id: {lines:?}"
            );
            let id = lines[0]["id"].as_u64().expect("the audit id is a number");
            let trace = lines[0]["call"]
                .as_str()
                .expect("the begin line names its trace")
                .to_owned();
            assert_eq!(
                trace,
                format!("call-{id}"),
                "the begin trace is minted from the pair's id: {lines:?}"
            );
            assert_eq!(lines[0]["peer"], caller_peer, "{lines:?}");
            assert_eq!(lines[1]["peer"], caller_peer, "{lines:?}");
            assert_eq!(lines[0]["transport"], "mesh", "{lines:?}");
            assert_eq!(lines[1]["transport"], "mesh", "{lines:?}");
            (id, trace)
        }

        crate::mcp::reset_authorize_calls();

        // A dials B on a signed one-shot route.
        let mut a_dialer = dialer(&a, true);
        a_dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let route_ab = route_with_epoch(&a.peer_id(), &b.peer_id(), u64::MAX);
        let grant_b = grant_for(&b.peer_id(), &["state.get"], now_ms() + 60_000);
        let dialed_ab = timeout(
            PATIENCE,
            a_dialer.dial(
                &route_ab,
                &signing().verifying_key(),
                state_call(501),
                Some(grant_b),
                "call-501",
            ),
        )
        .await
        .expect("the A-to-B dial timed out")
        .expect("A dials the serving B on the signed route");
        assert_eq!(
            dialed_ab.answer["result"]["id"], 501,
            "{}",
            dialed_ab.answer
        );
        assert_eq!(dialed_ab.peer_id, b.peer_id());

        // B dials A back, on its own signed one-shot route, while A is still serving.
        let mut b_dialer = dialer(&b, true);
        b_dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let route_ba = route_with_epoch(&b.peer_id(), &a.peer_id(), u64::MAX);
        let grant_a = grant_for(&a.peer_id(), &["state.get"], now_ms() + 60_000);
        let dialed_ba = timeout(
            PATIENCE,
            b_dialer.dial(
                &route_ba,
                &signing().verifying_key(),
                state_call(502),
                Some(grant_a),
                "call-502",
            ),
        )
        .await
        .expect("the B-to-A dial timed out")
        .expect("B dials the serving A on the signed route");
        assert_eq!(
            dialed_ba.answer["result"]["id"], 502,
            "{}",
            dialed_ba.answer
        );
        assert_eq!(dialed_ba.peer_id, a.peer_id());

        // One authorize per direction, counted where it ran: both callees, same process here.
        assert_eq!(
            crate::mcp::authorize_calls(),
            2,
            "one authorize for each direction's call"
        );

        // Each callee wrote exactly its own pair, against the other's authenticated peer key.
        // The trace is minted per device process from that device's audit counter, so the two
        // in-process devices may mint the same `call-{id}` spelling for their own pairs; what
        // must hold is each pair's internal consistency (checked in `callee_pair`) and that the
        // pairs name opposite peers.
        let (_b_id, _b_trace) = callee_pair(&b, &a.peer_id());
        let (_a_id, _a_trace) = callee_pair(&a, &b.peer_id());

        // Each caller left its one defer ingress row under the call name the dial carried,
        // naming the peer the route named - and no second ingress row from the other direction.
        for (device, target_peer, call) in
            [(&a, b.peer_id(), "call-501"), (&b, a.peer_id(), "call-502")]
        {
            let ingress: Vec<Value> = audit_lines(&device.config)
                .into_iter()
                .filter(|line| line["tool"] == "mesh.dial")
                .collect();
            assert_eq!(ingress.len(), 1, "one caller ingress row: {ingress:?}");
            assert_eq!(ingress[0]["decision"], "defer", "{ingress:?}");
            assert_eq!(ingress[0]["call"], call, "{ingress:?}");
            assert_eq!(ingress[0]["peer"], target_peer, "{ingress:?}");
        }
    }

    // ---- C2-5: peer revocation ----

    /// Pin one signed revocation snapshot naming `peers` into `pin`.
    fn revoke(pin: &crate::revocations::RevocationPin, peers: &[&str]) {
        let signer = signing();
        let workspace = "07".repeat(16);
        let peers: Vec<String> = peers.iter().map(|peer| (*peer).to_owned()).collect();
        let mut snapshot = summrise_protocol::revocations::PeerRevocationsV1::new(
            &workspace,
            1,
            1_000,
            peers,
            &"00".repeat(64),
        )
        .expect("a valid snapshot");
        snapshot.signature = hex(&signer
            .sign(snapshot.canonical_message().as_bytes())
            .to_bytes());
        pin.apply(&snapshot, &signer.verifying_key(), &workspace, 1)
            .expect("the snapshot applies");
    }

    #[tokio::test]
    async fn a_revoked_peer_channel_is_refused_before_a_frame() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer, target) = ordered(
            device("mesh-revoked-entry-a", &broker, Some(relay)),
            device("mesh-revoked-entry-b", &broker, Some(relay)),
        );
        revoke(&target.server.revocations(), &[&dialer.peer_id()]);
        let (_session, mut channel, _serving) = connect(&dialer, &target).await;
        let read = timeout(PATIENCE, channel.recv_frame())
            .await
            .expect("the close is bounded");
        assert!(
            read.is_err(),
            "a revoked peer's channel is closed before a frame is read: {read:?}"
        );
    }

    #[tokio::test]
    async fn a_revoked_peer_frame_is_one_admit_pass_one_audit_row() {
        let mut pair = pair("mesh-revoked-admit").await;
        // One warm-up exchange proves the channel's handler is already in its read loop: the
        // entry check has run, so the next frame reaches the admission pass.
        let warmup = pair
            .exchange(json!({ "id": 6, "mcp": state_call(400) }))
            .await;
        assert!(
            warmup.get("error").is_some(),
            "a grantless frame is refused, not run: {warmup}"
        );
        revoke(
            &pair.target.server.revocations(),
            &[&pair._dialer.peer_id()],
        );
        crate::mcp::reset_authorize_calls();
        let before = audit_lines(&pair.target.config).len();
        let reply = pair
            .ask(
                state_call(401),
                Some(grant_for(
                    &pair.target.peer_id(),
                    &["state.get"],
                    now_ms() + 60_000,
                )),
            )
            .await;
        assert!(
            reply.get("error").is_some(),
            "the frame is refused, not run: {reply}"
        );
        assert_eq!(
            reply["error"]["error"]["code"],
            remote::GRANT_REFUSAL_CODE,
            "{reply}"
        );
        assert_eq!(
            crate::mcp::authorize_calls(),
            0,
            "the refusal never reaches the one authorize"
        );
        let lines = audit_lines(&pair.target.config);
        let written = &lines[before..];
        assert_eq!(written.len(), 2, "exactly one begin/end pair: {written:?}");
        assert_eq!(written[0]["event"], "begin");
        assert_eq!(written[0]["decision"], "deny");
        assert_eq!(written[1]["event"], "end");
        assert_eq!(written[1]["error_kind"], "revoked_peer");
    }

    #[tokio::test]
    async fn a_revoked_target_is_not_dialled() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer_device, target) = ordered(
            device("mesh-revoked-dial-a", &broker, Some(relay)),
            device("mesh-revoked-dial-b", &broker, Some(relay)),
        );
        let _target_serving = start_serving(&target).await;
        revoke(dialer_device.server.revocations(), &[&target.peer_id()]);
        let mut dialer = dialer(&dialer_device, true);
        dialer.link.punch_timeout_ms = DIRECT_PUNCH_TIMEOUT_MS;
        let route = route_for(&dialer_device.peer_id(), &target.peer_id(), Vec::new());
        let grant = grant_for(&target.peer_id(), &["state.get"], now_ms() + 60_000);
        let error = dialer
            .dial(
                &route,
                &signing().verifying_key(),
                state_call(402),
                Some(grant),
                "call-402",
            )
            .await
            .expect_err("a revoked target is not dialled");
        assert!(matches!(error, DialError::RevokedPeer), "{error}");
        assert!(!dialer.has_session(), "no second session was opened");
        let lines = audit_lines(&dialer_device.config);
        assert_eq!(lines.len(), 1, "one ingress row: {lines:?}");
        assert_eq!(lines[0]["tool"], "mesh.dial");
        assert_eq!(lines[0]["refused"], "revoked_peer");
    }

    #[tokio::test]
    async fn a_non_revoked_peer_is_unaffected() {
        let mut pair = pair("mesh-revoked-other").await;
        revoke(&pair.target.server.revocations(), &[&"ef".repeat(32)]);
        let reply = pair
            .ask(
                state_call(403),
                Some(grant_for(
                    &pair.target.peer_id(),
                    &["state.get"],
                    now_ms() + 60_000,
                )),
            )
            .await;
        assert!(reply.get("result").is_some(), "{reply}");
    }

    #[tokio::test]
    async fn a_device_with_its_own_id_revoked_stops_serving() {
        let broker = start_broker().await;
        let relay = start_relay().await;
        let (dialer, target) = ordered(
            device("mesh-revoked-self-a", &broker, Some(relay)),
            device("mesh-revoked-self-b", &broker, Some(relay)),
        );
        revoke(&target.server.revocations(), &[&target.peer_id()]);
        let (_session, mut channel, _serving) = connect(&dialer, &target).await;
        let read = timeout(PATIENCE, channel.recv_frame())
            .await
            .expect("the close is bounded");
        assert!(
            read.is_err(),
            "a device whose own identity is revoked stops serving: {read:?}"
        );
    }
}
