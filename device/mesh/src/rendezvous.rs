//! The rendezvous: a signed address book, a signed doorbell, and the client
//! that speaks to it.
//!
//! A rendezvous answers one question: **"where did this peer say it was, and
//! when?"** It is not a message queue, a proxy, or a control plane. It stores
//! candidates — addresses to try — and, for a peer that is not in `connect`,
//! one **connect request**: a signed note asking a second peer to meet the
//! requester at a named relay session. That note carries three names and two
//! stamps, never a frame, a payload, or a tool call, and the broker hands it
//! out only once. Everything the peers actually say to each other travels over
//! QUIC, or through the relay's opaque splice.
//!
//! The only thing a peer can learn here is a hint about where to dial, or a
//! relay session id to meet at; the pinned identity in [`crate::endpoint`] and
//! the hello inside [`crate::relay_tls`] decide whether the meeting reached the
//! right machine.
//!
//! **The peer id is the public key.** The signed hello names an arbitrary
//! control-plane id because a resolver stands behind it. A registration has
//! no resolver: the broker has never heard of the peer before it registers.
//! So `peer_id` here is the peer's Ed25519 public key in hex, and the
//! signature is checked against the key that `peer_id` names. A peer can
//! publish only its own addresses; publishing someone else's requires their
//! key. The broker stays a phone book — it just refuses a forged entry.
//!
//! **The address is a hypothesis, not a fact.** A box's egress address may
//! differ by destination and may change over time, so a candidate is where
//! the peer believed it could be reached when it registered. A stale or
//! hostile candidate costs a failed handshake, never a connection to the
//! wrong machine.
//!
//! **The address book carries addresses and nothing else.** A registration
//! publishes where a peer can be reached; service names and workspace facts
//! are the console directory's, and are never published here. A candidate is
//! a transport kind and an address, not a capability, and `peer_id` names a
//! key, not an owner: no field in a registration could say what a peer offers
//! or whose it is.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
mod http;

#[cfg(test)]
use http::host_of;
pub use http::REQUEST_TIMEOUT;
use http::{request, response_detail};

use crate::hello::PublicKey;
use crate::keys::{self, Identity, KeyError, SIGNATURE_BYTES};

/// How a candidate says it can be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CandidateKind {
    /// A UDP path for a hole punch or QUIC.
    Udp,
    /// A TCP path, such as the relay's session listener.
    Tcp,
}

impl CandidateKind {
    /// The wire spelling of this kind, used in the signed message.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Udp => "udp",
            Self::Tcp => "tcp",
        }
    }
}

impl std::fmt::Display for CandidateKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One address a peer says it can be reached at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    /// Whether this is a UDP or a TCP candidate.
    pub kind: CandidateKind,
    /// The address, exactly as the peer spelled it.
    pub addr: String,
    /// When the peer observed this address, in Unix milliseconds.
    pub seen_at_ms: u64,
}

impl Candidate {
    /// A candidate observed at `seen_at_ms`.
    pub fn new(kind: CandidateKind, addr: impl Into<String>, seen_at_ms: u64) -> Self {
        Self {
            kind,
            addr: addr.into(),
            seen_at_ms,
        }
    }
}

/// What a peer publishes: its addresses, and a signature over them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    /// The peer's Ed25519 public key in hex. This **is** the peer's name.
    pub peer_id: String,
    /// The addresses the peer asks to be reached at, in preference order.
    pub candidates: Vec<Candidate>,
    /// When this registration was signed, in Unix milliseconds.
    pub issued_at_ms: u64,
    /// How long the registration is useful, in milliseconds.
    pub ttl_ms: u64,
    /// The Ed25519 signature over [`Registration::signed_message`].
    pub sig: Vec<u8>,
}

impl Registration {
    /// Sign a fresh registration with `identity`.
    ///
    /// The peer id is taken from the identity: a registration cannot claim a
    /// name whose key it does not hold.
    pub fn sign(
        identity: &Identity,
        candidates: Vec<Candidate>,
        issued_at_ms: u64,
        ttl_ms: u64,
    ) -> Self {
        let peer_id = identity.public_hex();
        let mut registration = Self {
            peer_id,
            candidates,
            issued_at_ms,
            ttl_ms,
            sig: Vec::new(),
        };
        registration.sig = identity.sign(&registration.signed_message()).to_vec();
        registration
    }

    /// The exact bytes the signature covers.
    ///
    /// `{peer_id}\n{issued_at_ms}\n{ttl_ms}\n{kind:addr,kind:addr,…}` — the
    /// candidates in order, each with its kind, and no trailing separator.
    /// Moving a candidate, changing its kind, dropping one, or reordering
    /// them changes the bytes.
    pub fn signed_message(&self) -> Vec<u8> {
        let candidates = self
            .candidates
            .iter()
            .map(|candidate| format!("{}:{}", candidate.kind, candidate.addr))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{}\n{}\n{}\n{}",
            self.peer_id, self.issued_at_ms, self.ttl_ms, candidates
        )
        .into_bytes()
    }

    /// Verify this registration against a public key.
    pub fn verify(&self, public: &PublicKey) -> Result<(), RendezvousError> {
        let signature: [u8; SIGNATURE_BYTES] = self.sig.as_slice().try_into().map_err(|_| {
            RendezvousError::Malformed(format!(
                "an Ed25519 signature is {SIGNATURE_BYTES} bytes; this one is {}",
                self.sig.len()
            ))
        })?;
        keys::verify(public, &self.signed_message(), &signature).map_err(|error| match error {
            KeyError::BadSignature => RendezvousError::BadSignature,
            other => RendezvousError::Malformed(format!(
                "the registration's signature cannot be checked: {other}"
            )),
        })
    }

    /// Verify this registration against the key its `peer_id` names.
    ///
    /// This is the broker's check: a peer id that is not a public key is a
    /// malformed registration, not a signature failure.
    pub fn verify_self(&self) -> Result<(), RendezvousError> {
        let public = Identity::public_from_hex(&self.peer_id).map_err(|error| {
            RendezvousError::Malformed(format!(
                "the registration's peer id is not a mesh public key: {error}"
            ))
        })?;
        self.verify(&public)
    }

    /// Whether this registration is past its ttl at `now_ms`.
    ///
    /// Fresh while `now_ms <= issued_at_ms + ttl_ms`. A clock that runs
    /// backwards cannot make a registration stale, and a registration is
    /// fresh exactly at its expiry instant — "older than its ttl" is strict.
    pub fn is_stale(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.issued_at_ms) > self.ttl_ms
    }
}

/// The exact bytes a poll signature covers.
///
/// `poll\n{peer_id}\n{now_ms}`. The peer is the only party that can produce it, so the broker hands
/// an inbox to its owner instead of to whoever knows the key (which is public).
pub fn poll_message(peer_id: &str, now_ms: u64) -> Vec<u8> {
    format!("poll\n{peer_id}\n{now_ms}").into_bytes()
}

/// How far a poll's timestamp may differ from the broker's clock.
///
/// The signature is replayable inside this window (the URL carries it), which is the price of a GET;
/// the queue is drained once, so a replayed poll finds it empty. Two minutes is generous for clock
/// drift between two machines on the same tailnet, and short enough that a captured URL is not useful
/// for long.
pub const POLL_SKEW_MS: u64 = 2 * 60 * 1000;

/// How many candidates one lookup may contribute to a dial.
///
/// The list is written by a peer; the dialer pays a QUIC handshake per address it tries. A device
/// publishes a handful (its observed address, a local fallback, maybe a note's), so eight is generous
/// and bounds what one hostile registration can cost a punch.
pub const MAX_CANDIDATES: usize = 8;

/// What a lookup returns: the fresh candidates and the freshness stamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookupResponse {
    /// When the registration was signed, in Unix milliseconds.
    pub issued_at_ms: u64,
    /// The candidates the peer published, in its order.
    pub candidates: Vec<Candidate>,
}

/// A signed note asking one peer to meet another at a named relay session.
///
/// This is the rendezvous's second kind of value, and the only one that exists
/// because a peer may be idle: a `connect` that falls to the relay publishes
/// the pair's relay session id here, so a peer that is already in `serve` can
/// learn where to meet it without both ends calling `connect` at the same
/// instant.
///
/// **It carries no payload.** The fields are the two peer ids, the relay
/// session id and two stamps; there is no frame, no tool call, and no byte the
/// peers will exchange. The relay session id is a name, not a secret: the two
/// ends still run the TLS session inside the splice and pin each other's keys,
/// so a forged request can delay a connection but cannot impersonate a peer.
///
/// The signature covers `"request\n{requester_id}\n{target_id}\n{session_id}\n
/// {issued_at_ms}"`, with no trailing separator. `ttl_ms` is deliberately not
/// signed: it is the requester's patience, not part of who is asking, and
/// changing it changes how long the note is offered rather than the identity
/// it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectRequest {
    /// The requester's Ed25519 public key in hex. This **is** the requester.
    pub requester_id: String,
    /// The public key in hex of the peer the requester wants to meet.
    pub target_id: String,
    /// The relay session id both ends will pair on.
    pub session_id: String,
    /// When the request was signed, in Unix milliseconds.
    pub issued_at_ms: u64,
    /// How long the request is useful, in milliseconds.
    pub ttl_ms: u64,
    /// The Ed25519 signature over [`ConnectRequest::signed_message`].
    pub sig: Vec<u8>,
}

impl ConnectRequest {
    /// Sign a fresh request with `identity`.
    ///
    /// `requester_id` is taken from the identity: a request cannot claim a
    /// name whose key it does not hold.
    pub fn sign(
        identity: &Identity,
        target_id: impl Into<String>,
        session_id: impl Into<String>,
        issued_at_ms: u64,
        ttl_ms: u64,
    ) -> Self {
        let mut request = Self {
            requester_id: identity.public_hex(),
            target_id: target_id.into(),
            session_id: session_id.into(),
            issued_at_ms,
            ttl_ms,
            sig: Vec::new(),
        };
        request.sig = identity.sign(&request.signed_message()).to_vec();
        request
    }

    /// The exact bytes the signature covers.
    ///
    /// `"request\n{requester_id}\n{target_id}\n{session_id}\n{issued_at_ms}"`.
    /// Moving the request to another target, naming another relay session, or
    /// changing its instant changes the bytes.
    pub fn signed_message(&self) -> Vec<u8> {
        format!(
            "request\n{}\n{}\n{}\n{}",
            self.requester_id, self.target_id, self.session_id, self.issued_at_ms
        )
        .into_bytes()
    }

    /// Verify this request against a public key.
    pub fn verify(&self, public: &PublicKey) -> Result<(), RendezvousError> {
        let signature: [u8; SIGNATURE_BYTES] = self.sig.as_slice().try_into().map_err(|_| {
            RendezvousError::Malformed(format!(
                "an Ed25519 signature is {SIGNATURE_BYTES} bytes; this one is {}",
                self.sig.len()
            ))
        })?;
        keys::verify(public, &self.signed_message(), &signature).map_err(|error| match error {
            KeyError::BadSignature => RendezvousError::BadSignature,
            other => RendezvousError::Malformed(format!(
                "the connect request's signature cannot be checked: {other}"
            )),
        })
    }

    /// Verify this request against the key its `requester_id` names.
    ///
    /// This is the broker's check: a requester id that is not a public key is
    /// a malformed request, not a signature failure.
    pub fn verify_self(&self) -> Result<(), RendezvousError> {
        let public = Identity::public_from_hex(&self.requester_id).map_err(|error| {
            RendezvousError::Malformed(format!(
                "the connect request's requester id is not a mesh public key: {error}"
            ))
        })?;
        self.verify(&public)
    }

    /// Whether this request is past its ttl at `now_ms`.
    ///
    /// Fresh while `now_ms <= issued_at_ms + ttl_ms`, the same strict
    /// "older than its ttl" rule a [`Registration`] uses.
    pub fn is_expired(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.issued_at_ms) > self.ttl_ms
    }
}

/// What a poll of a peer's connect-request inbox returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestsResponse {
    /// The unexpired requests that were waiting for the peer, in arrival order.
    pub requests: Vec<ConnectRequest>,
}

/// Why a registration or a rendezvous exchange was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RendezvousError {
    /// The broker URL is not a plain `http://host:port` origin.
    BadUrl(String),
    /// The registration or the broker's answer had the wrong shape.
    Malformed(String),
    /// The signature does not verify against the key the peer id names.
    BadSignature,
    /// The broker has no fresh registration for this peer.
    UnknownPeer(String),
    /// The broker's registration table is full; a new peer cannot register
    /// until an existing one is swept or refreshed away.
    TableFull,
    /// The broker answered with a status the client does not accept.
    Refused {
        /// The HTTP status.
        status: u16,
        /// The broker's explanation, if it sent one.
        detail: String,
    },
    /// The connection failed.
    Io(std::io::ErrorKind),
    /// The exchange did not complete in time.
    Timeout,
    /// The TLS handshake with the broker failed.
    Tls(String),
    /// The broker presented a certificate that does not carry the pinned key.
    PinMismatch,
}

impl std::fmt::Display for RendezvousError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadUrl(message) => write!(f, "not a mesh broker URL: {message}"),
            Self::Malformed(message) => write!(f, "not a mesh rendezvous message: {message}"),
            Self::BadSignature => {
                f.write_str("the rendezvous registration's signature does not verify")
            }
            Self::UnknownPeer(peer_id) => {
                write!(f, "the rendezvous has no fresh registration for {peer_id}")
            }
            Self::TableFull => f.write_str("the rendezvous registration table is full"),
            Self::Refused { status, detail } => {
                write!(
                    f,
                    "the rendezvous refused the request with {status}: {detail}"
                )
            }
            Self::Io(kind) => write!(f, "the rendezvous connection failed: {kind:?}"),
            Self::Timeout => f.write_str("the rendezvous did not answer in time"),
            Self::Tls(detail) => write!(f, "the broker's TLS handshake failed: {detail}"),
            Self::PinMismatch => {
                f.write_str("the broker presented a certificate that does not carry the pinned key")
            }
        }
    }
}

impl std::error::Error for RendezvousError {}

impl From<std::io::Error> for RendezvousError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind())
    }
}

mod broker_url;

pub use broker_url::{
    is_local_or_private, parse_broker_list, parse_broker_list_trusted, parse_broker_list_with,
    parse_relay_list, BrokerEndpoint, BrokerTrust, MAX_BROKERS, MAX_RELAYS,
};

/// The clock a client uses, as a pure input rather than a hidden `SystemTime`.
type Clock = std::sync::Arc<dyn Fn() -> u64 + Send + Sync>;

/// When the system clock says it is, in Unix milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

/// The rendezvous client: one identity, the candidates it wants published,
/// and the clock that stamps both the registration and the lookup.
///
/// It speaks HTTP/1.1 over one TCP connection per request — `Connection:
/// close`, a bounded answer. The stream is plaintext on the local/tailnet
/// boundary and TLS 1.3 when the broker URL is `https` and [`BrokerTrust`]
/// carries its pin. There is no connection pool on purpose.
///
/// Validate a broker URL without contacting it: the same rule every request applies.
///
/// Returns the canonical `host:port` authority (a trailing slash is accepted and stripped). This is
/// the console's startup check - a console that named an impossible broker should say so at start,
/// not on the first readiness request. The full grammar (pin pairing, plaintext boundary) lives in
/// [`BrokerEndpoint::parse`]; this keeps the older authority-only answer.
pub fn validate_broker_url(broker_url: &str) -> Result<String, RendezvousError> {
    BrokerEndpoint::parse(broker_url).map(|endpoint| endpoint.authority())
}

/// Ask a broker for a peer's current candidates, WITHOUT holding an identity.
///
/// A lookup is unauthenticated and signs nothing, so the console (or any readiness probe) can ask
/// "is this peer registered right now?" without a key of its own. `now_ms` is the caller's clock; the
/// broker ignores it for freshness (its own clock decides), but it remains in the wire for
/// compatibility. `timeout` bounds the whole exchange.
pub async fn lookup_candidates(
    broker_url: &str,
    peer_id: &str,
    now_ms: u64,
    timeout: std::time::Duration,
    trust: &BrokerTrust,
) -> Result<Vec<Candidate>, RendezvousError> {
    // The broker's path segment is a hex key; canonicalising it here keeps the request path to bytes
    // that cannot mean anything else.
    let key = Identity::public_from_hex(peer_id).map_err(|error| {
        RendezvousError::Malformed(format!("{peer_id:?} is not a mesh peer id: {error}"))
    })?;
    let peer_id = keys::hex_encode(&key);
    let path = format!("/lookup/{peer_id}?now_ms={now_ms}");

    let (status, body) = request(broker_url, trust, "GET", &path, None, timeout).await?;
    match status {
        200 => {
            let answer: LookupResponse = serde_json::from_slice(&body)
                .map_err(|error| RendezvousError::Malformed(error.to_string()))?;
            // THE LIST COMES FROM ANOTHER PEER, through the broker. A registration may name a
            // thousand addresses (the broker's body cap allows it), and every one of them is a QUIC
            // handshake the dialer would pay for; a handful is what a real device publishes.
            let mut candidates = answer.candidates;
            if candidates.len() > MAX_CANDIDATES {
                candidates.truncate(MAX_CANDIDATES);
            }
            Ok(candidates)
        }
        404 => Err(RendezvousError::UnknownPeer(peer_id)),
        status => Err(RendezvousError::Refused {
            status,
            detail: response_detail(&body),
        }),
    }
}

/// Ask a broker whether it is alive, WITHOUT holding an identity.
///
/// `GET /health` is the broker's liveness answer and names nothing about its
/// table, so a console (or any readiness probe) can ask it with no key of its
/// own. A timeout is [`RendezvousError::Timeout`]; any other status is
/// [`RendezvousError::Refused`].
pub async fn broker_health(
    broker_url: &str,
    timeout: Duration,
    trust: &BrokerTrust,
) -> Result<(), RendezvousError> {
    let (status, body) = request(broker_url, trust, "GET", "/health", None, timeout).await?;
    match status {
        200 => Ok(()),
        status => Err(RendezvousError::Refused {
            status,
            detail: response_detail(&body),
        }),
    }
}

/// It is [`Clone`] because a serving session hands one copy to its inbox
/// poller task while the session keeps its own.
#[derive(Clone)]
pub struct Rendezvous {
    identity: Identity,
    candidates: Vec<Candidate>,
    ttl_ms: u64,
    clock: Clock,
    /// How long one exchange — connect, write and answer — may take. The
    /// session sets this from its configuration; a standalone client gets
    /// [`REQUEST_TIMEOUT`].
    request_timeout: Duration,
    /// What this client trusts about the broker: its pins and whether public
    /// plaintext was explicitly allowed. Empty by default (the loopback broker).
    broker_trust: BrokerTrust,
}

impl Rendezvous {
    /// A client whose stamps come from the system clock.
    pub fn new(identity: Identity, candidates: Vec<Candidate>, ttl_ms: u64) -> Self {
        Self::with_clock(identity, candidates, ttl_ms, now_ms)
    }

    /// A client with an injected clock, so a test can move time.
    pub fn with_clock<F>(
        identity: Identity,
        candidates: Vec<Candidate>,
        ttl_ms: u64,
        clock: F,
    ) -> Self
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
        Self {
            identity,
            candidates,
            ttl_ms,
            clock: Arc::new(clock),
            request_timeout: REQUEST_TIMEOUT,
            broker_trust: BrokerTrust::default(),
        }
    }

    /// Bound each exchange by `request_timeout` instead of [`REQUEST_TIMEOUT`].
    ///
    /// This is the client's transport patience, not a path deadline: the
    /// session passes its configured lookup timeout here and turns a timeout
    /// into a typed rendezvous error rather than a `Path` tick.
    pub fn with_timeout(mut self, request_timeout: Duration) -> Self {
        self.request_timeout = request_timeout.max(Duration::from_millis(1));
        self
    }

    /// Trust `broker_trust` when dialing: the broker's pins and whether public
    /// plaintext was explicitly allowed.
    pub fn with_broker_trust(mut self, broker_trust: BrokerTrust) -> Self {
        self.broker_trust = broker_trust;
        self
    }

    /// This client's peer id — the hex public key it registers under.
    pub fn peer_id(&self) -> String {
        self.identity.public_hex()
    }

    /// The registration this client would publish, signed now.
    pub fn registration(&self) -> Registration {
        Registration::sign(
            &self.identity,
            self.candidates.clone(),
            (self.clock)(),
            self.ttl_ms,
        )
    }

    /// Publish the candidates at `broker_url`.
    pub async fn register(&self, broker_url: &str) -> Result<(), RendezvousError> {
        let registration = self.registration();
        let body = serde_json::to_vec(&registration)
            .map_err(|error| RendezvousError::Malformed(error.to_string()))?;
        let (status, answer) = request(
            broker_url,
            &self.broker_trust,
            "POST",
            "/register",
            Some(&body),
            self.request_timeout,
        )
        .await?;
        match status {
            200..=299 => Ok(()),
            // The broker's admission refusal has its own name: a caller can
            // tell "the table is full" from a malformed or refused body.
            429 => Err(RendezvousError::TableFull),
            status => Err(RendezvousError::Refused {
                status,
                detail: response_detail(&answer),
            }),
        }
    }

    /// Ask `broker_url` where `peer_id` said it was.
    pub async fn lookup(
        &self,
        broker_url: &str,
        peer_id: &str,
    ) -> Result<Vec<Candidate>, RendezvousError> {
        lookup_candidates(
            broker_url,
            peer_id,
            (self.clock)(),
            self.request_timeout,
            &self.broker_trust,
        )
        .await
    }

    /// Leave a signed connect request for `target_id` at `broker_url`.
    ///
    /// The request is signed with this client's identity and stamped by its
    /// clock, so a test can move time without sleeping. It returns the request
    /// that was accepted, including the ttl the caller asked for; the broker
    /// stores exactly those fields and hands them to the target once.
    pub async fn request(
        &self,
        broker_url: &str,
        target_id: &str,
        session_id: &str,
        ttl_ms: u64,
    ) -> Result<ConnectRequest, RendezvousError> {
        let note = self.signed_request(target_id, session_id, ttl_ms)?;
        self.leave_request(broker_url, &note).await?;
        Ok(note)
    }

    /// Sign one connect request for `target_id` without sending it.
    ///
    /// A dialer that has several brokers signs once and leaves the same bytes
    /// at each: the request is a value the brokers verify independently, so a
    /// second signature would be a second note, not a copy of the first.
    pub fn signed_request(
        &self,
        target_id: &str,
        session_id: &str,
        ttl_ms: u64,
    ) -> Result<ConnectRequest, RendezvousError> {
        let target_id = canonical_peer(target_id)?;
        Ok(ConnectRequest::sign(
            &self.identity,
            target_id,
            session_id,
            (self.clock)(),
            ttl_ms,
        ))
    }

    /// Leave an already-signed connect request at `broker_url`.
    pub async fn leave_request(
        &self,
        broker_url: &str,
        note: &ConnectRequest,
    ) -> Result<(), RendezvousError> {
        let body = serde_json::to_vec(note)
            .map_err(|error| RendezvousError::Malformed(error.to_string()))?;
        let path = format!("/request/{}", note.target_id);
        let (status, answer) = request(
            broker_url,
            &self.broker_trust,
            "POST",
            &path,
            Some(&body),
            self.request_timeout,
        )
        .await?;
        match status {
            // 204 is the broker's answer; any 2xx means the note was taken.
            200..=299 => Ok(()),
            404 => Err(RendezvousError::UnknownPeer(note.target_id.clone())),
            status => Err(RendezvousError::Refused {
                status,
                detail: response_detail(&answer),
            }),
        }
    }

    /// Take the unexpired connect requests waiting for `peer_id`.
    ///
    /// The broker's inbox is one-shot: whatever this call returns has already
    /// been removed, and the next poll sees only requests that arrived since.
    /// A request past its ttl is dropped by the broker, never returned.
    pub async fn requests(
        &self,
        broker_url: &str,
        peer_id: &str,
    ) -> Result<Vec<ConnectRequest>, RendezvousError> {
        let peer_id = canonical_peer(peer_id)?;
        // The poll's stamp is wall time, not the registration clock a test injects: the broker
        // compares it with its own wall clock, and a test clock is a knob for ttl, not for freshness.
        let polled_at_ms = now_ms();
        // The broker verifies this against the key its registration names: knowing a peer's public
        // key is not the same as being that peer, and the inbox is the peer's own.
        let signature = self.identity.sign(&poll_message(&peer_id, polled_at_ms));
        let path = format!(
            "/requests/{peer_id}?now_ms={polled_at_ms}&sig={}",
            keys::hex_encode(&signature)
        );
        let (status, body) = request(
            broker_url,
            &self.broker_trust,
            "GET",
            &path,
            None,
            self.request_timeout,
        )
        .await?;
        match status {
            200 => {
                let answer: RequestsResponse = serde_json::from_slice(&body)
                    .map_err(|error| RendezvousError::Malformed(error.to_string()))?;
                Ok(answer.requests)
            }
            404 => Err(RendezvousError::UnknownPeer(peer_id)),
            status => Err(RendezvousError::Refused {
                status,
                detail: response_detail(&body),
            }),
        }
    }
}

/// A peer id as the canonical lowercase hex key the broker indexes.
fn canonical_peer(peer_id: &str) -> Result<String, RendezvousError> {
    let key = Identity::public_from_hex(peer_id).map_err(|error| {
        RendezvousError::Malformed(format!("{peer_id:?} is not a mesh peer id: {error}"))
    })?;
    Ok(keys::hex_encode(&key))
}

#[cfg(test)]
mod tests;
