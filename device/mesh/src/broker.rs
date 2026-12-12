//! The rendezvous broker: an address book and a doorbell over HTTP/JSON.
//!
//! The broker knows four verbs:
//!
//! - `GET /health` - liveness: `{v, service, status}` and nothing about the table.
//! - `POST /register` — upsert one [`Registration`] by `peer_id`, after
//!   verifying its signature. A forged entry is refused; it never replaces
//!   the good one.
//! - `GET /lookup/:peer_id?now_ms=…` — the peer's fresh candidates and the
//!   registration's `issued_at_ms`.
//! - `POST /request/:target` — leave one signed [`ConnectRequest`] for
//!   `target`, after verifying the requester's signature and that `target`
//!   has registered. A target that never registered is not awaiting, so it
//!   is a 404.
//! - `GET /requests/:target?now_ms=…` — hand the target its unexpired
//!   connect requests **once**. A request past its `ttl_ms` is dropped; a
//!   served request is removed before it is answered.
//!
//! `now_ms` is a query parameter and is still REQUIRED, but the broker does
//! not use it: freshness is the broker's own clock, measured from the moment
//! the broker RECEIVED a registration. It was the caller's clock until
//! 2026-10-25, and that was a defect rather than a test convenience: any
//! unauthenticated `GET /lookup/:id?now_ms=<far future>` swept every other
//! registration out of the table, and a device with a clock five minutes fast
//! did the same by accident. The signed `ttl_ms` still travels and still
//! bounds an entry — from receipt, not from the peer's own stamp — and a
//! registration whose `ttl_ms` exceeds [`MAX_REGISTRATION_TTL_MS`] is refused,
//! because a peer may sign any number it likes and one entry must not hold a
//! slot for a year.
//!
//! **THE INBOX IS BOUNDED THE SAME WAY.** A connect request's signed `ttl_ms` is
//! capped at [`MAX_REQUEST_TTL_MS`], a target may have at most
//! [`MAX_REQUESTS_PER_TARGET`] notes waiting, and the broker holds at most
//! [`MAX_QUEUED_REQUESTS`] across every target; both refusals are a typed
//! `429 inbox_full`. Registrations are cheap, so a per-target cap alone would
//! not bound memory — an attacker with many identities could multiply it.
//!
//! **THE REQUEST INBOX IS METADATA ONLY.** A [`ConnectRequest`] holds a
//! requester id, a target id and a relay session id — the three names two
//! peers need in order to meet — plus a signature and its freshness stamps.
//! It has no payload. The broker never stores a frame, a request body meant
//! for a peer, a response, or a tool call, and no route here can return one;
//! a path the router does not know is a 404 from axum itself. When the mesh
//! carries traffic it goes peer-to-peer over QUIC, or through the phase-2b
//! relay as an opaque stream — never through this table. The doc comment is
//! the promise; the `the_broker_has_no_tool_route` test is the proof.
//!
//! The plaintext listener is the default. [`crate::broker_tls`] serves this
//! same router over TLS 1.3 when the operator gives the broker a persisted
//! identity, and [`is_local_address`] is the bind boundary that keeps a
//! plaintext broker on loopback, a private network or a tailnet.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use axum::Router;
use tokio::net::TcpListener;

use crate::rendezvous::{ConnectRequest, Registration};

/// The largest registration or connect-request body the broker will parse,
/// in bytes.
///
/// A registration is a handful of addresses and a signature, and a connect
/// request is three names and two stamps; 64 KiB is already far more than an
/// honest peer sends, and the cap means a client cannot make the broker buffer
/// an arbitrary body before the JSON parser rejects it.
pub const MAX_REGISTRATION_BYTES: usize = 64 * 1024;

/// The most registrations one broker holds, by default.
///
/// A registration is a peer id, a short candidate list, two stamps and a
/// signature — a few hundred bytes of heap each — so this is a memory bound
/// and an admission policy at once. A broker at the cap answers a *new* peer
/// with `429 table_full`; an existing peer can still refresh its own entry,
/// because an upsert does not grow the table. 4096 peers is far more than one
/// phase-2 deployment, while keeping the table small enough that the sweep on
/// every insert and lookup is cheap.
pub const MAX_REGISTRATIONS: usize = 4096;

/// The longest `ttl_ms` a registration may ask for, in milliseconds.
///
/// Five minutes is ten times the default refresh interval (10 s) and ten times
/// the default ttl (30 s): long enough for a slow or briefly disconnected peer
/// to keep its slot, short enough that a signed `u64::MAX` cannot. A peer may
/// sign any ttl it likes; this is the broker's bound on what it will STORE.
pub const MAX_REGISTRATION_TTL_MS: u64 = 5 * 60 * 1000;

/// The longest `ttl_ms` a connect request may ask for, in milliseconds.
///
/// A connect request is a doorbell for a rendezvous that is happening NOW — the relay pairing starts as
/// soon as the target polls — so five minutes is already far past useful, and it is the same ceiling as
/// a registration. A peer signs its own value; this is the broker's bound on what it will STORE.
pub const MAX_REQUEST_TTL_MS: u64 = 5 * 60 * 1000;

/// The most connect requests one target may have waiting.
///
/// A target that polls takes its queue whole, so a longer queue is one nobody is reading; one key can
/// otherwise fill a stranger's inbox faster than they drain it.
pub const MAX_REQUESTS_PER_TARGET: usize = 32;

/// The most connect requests the broker holds across every target.
///
/// A per-target cap alone is not a memory bound: registrations are cheap and an attacker can hold many
/// targets at once. 4096 notes of a few hundred bytes each is a table-sized bound, not a policy on who
/// may be told about a peer.
pub const MAX_QUEUED_REQUESTS: usize = 4096;

/// One stored registration and the broker's receipt time.
///
/// **THE RECEIPT TIME IS THE BROKER'S, NEVER THE PEER'S.** Expiry measures the
/// signed `ttl_ms` from the moment the broker accepted the entry, so a
/// registration dated in the year 3000 cannot hold a slot for longer than any
/// other — and the peer's `issued_at_ms` still travels (it is signed, and a
/// lookup returns it) without being trusted for freshness.
struct Entry {
    registration: Registration,
    received_at_ms: u64,
}

impl Entry {
    /// Whether this entry is past its signed ttl, measured from receipt.
    fn is_stale(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.received_at_ms) > self.registration.ttl_ms
    }
}

/// The broker's clock: milliseconds since the epoch, read only by the broker.
type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn system_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// The broker's table: one registration per peer id, with its receipt time.
type Table = Arc<Mutex<HashMap<String, Entry>>>;

/// The broker's connect-request inbox: the requests waiting for each target.
///
/// A queue holds the values as they arrived, each with the broker's RECEIPT time — the same rule the
/// registration table uses (see the module docs): a requester's clock decides nothing, so a peer whose
/// clock is wrong can still leave a note, and one whose clock is far ahead cannot make it live longer.
/// [`ConnectRequest`] deliberately has nowhere to put a payload.
type Inbox = Arc<Mutex<HashMap<String, Vec<QueuedRequest>>>>;

/// One waiting connect request and when the broker accepted it.
struct QueuedRequest {
    request: ConnectRequest,
    received_at_ms: u64,
}

impl QueuedRequest {
    /// Whether this note is past its signed ttl, measured from receipt.
    fn is_expired(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.received_at_ms) > self.request.ttl_ms
    }
}

/// A local rendezvous broker.
///
/// Cloning shares the table and the inbox: every router made from a clone sees
/// the same registrations and the same pending requests.
#[derive(Clone)]
pub struct Broker {
    table: Table,
    inbox: Inbox,
    /// The registration cap this broker enforces; [`MAX_REGISTRATIONS`]
    /// unless [`Broker::with_capacity`] chose another.
    max_registrations: usize,
    /// The broker's OWN clock. Never the caller's: see the module docs.
    clock: Clock,
    /// The per-target inbox cap; [`MAX_REQUESTS_PER_TARGET`] unless
    /// [`Broker::with_inbox_capacity`] chose another.
    max_requests_per_target: usize,
    /// The whole-broker inbox cap; [`MAX_QUEUED_REQUESTS`] unless
    /// [`Broker::with_inbox_capacity`] chose another.
    max_queued_requests: usize,
}

impl Default for Broker {
    fn default() -> Self {
        Self {
            table: Table::default(),
            inbox: Inbox::default(),
            max_registrations: MAX_REGISTRATIONS,
            clock: Arc::new(system_now_ms),
            max_requests_per_target: MAX_REQUESTS_PER_TARGET,
            max_queued_requests: MAX_QUEUED_REQUESTS,
        }
    }
}

impl std::fmt::Debug for Broker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Broker").finish_non_exhaustive()
    }
}

impl Broker {
    /// An empty broker with the default cap.
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty broker whose clock is `clock`.
    ///
    /// The seam a test moves time with, and the reason no test has to sleep for
    /// a ttl to elapse. Production uses [`system_now_ms`].
    pub fn with_clock(clock: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        Self {
            clock: Arc::new(clock),
            ..Self::default()
        }
    }

    /// An empty broker whose inbox caps are `per_target` and `total`.
    ///
    /// A test seam like [`Broker::with_capacity`]: the default caps are thousands of requests, and a
    /// test does not need thousands of signed notes to prove the refusal.
    pub fn with_inbox_capacity(per_target: usize, total: usize) -> Self {
        Self {
            max_requests_per_target: per_target,
            max_queued_requests: total,
            ..Self::default()
        }
    }

    /// The broker's current time, in milliseconds since the epoch.
    fn now(&self) -> u64 {
        (self.clock)()
    }

    /// An empty broker that admits at most `max_registrations` peers.
    ///
    /// The cap is a deployment knob and a test seam: a test does not need to
    /// generate thousands of identities to prove the refusal.
    pub fn with_capacity(max_registrations: usize) -> Self {
        Self {
            max_registrations,
            ..Self::default()
        }
    }

    /// The axum router, ready for `axum::serve` or `tower::ServiceExt`.
    pub fn router(&self) -> Router {
        Router::new()
            .route("/health", get(health))
            .route("/register", post(register))
            .route("/lookup/:peer_id", get(lookup))
            .route("/request/:target", post(leave_request))
            .route("/requests/:target", get(take_requests))
            .layer(DefaultBodyLimit::max(MAX_REGISTRATION_BYTES))
            .with_state(self.clone())
    }

    /// Serve until the listener fails.
    pub async fn serve(self, listener: TcpListener) -> std::io::Result<()> {
        axum::serve(listener, self.router()).await
    }

    /// Serve the same router over TLS 1.3, presenting `identity`.
    ///
    /// The plaintext [`Self::serve`] is unchanged and remains the default; an
    /// operator opts in by passing `--tls-identity`, and every client then
    /// pins the identity's public key.
    pub async fn serve_tls(
        self,
        listener: TcpListener,
        identity: crate::keys::Identity,
    ) -> std::io::Result<()> {
        crate::broker_tls::serve_tls(listener, self.router(), identity).await
    }
}

/// Whether a listener on this address stays inside the broker's local
/// boundary.
///
/// A plaintext broker is allowed only where the transport is already local or
/// encrypted: loopback, RFC 1918 private, link-local, IPv6 unique-local
/// (`fc00::/7`) and the IPv4 shared range (`100.64.0.0/10`, the tailnet).
/// Everything else - the wildcard, multicast, documentation ranges and the
/// public internet - is outside it. The broker binary refuses such a bind
/// unless it serves TLS, and the mesh client reuses this for its broker URL
/// policy so the two guards cannot drift.
pub fn is_local_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(address) => {
            address.is_loopback()
                || address.is_private()
                || address.is_link_local()
                // 100.64.0.0/10: the shared address space a tailnet uses.
                || (address.octets()[0] == 100 && (64..=127).contains(&address.octets()[1]))
        }
        IpAddr::V6(address) => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
    }
}

mod http;

use http::{health, leave_request, lookup, register, take_requests};

#[cfg(test)]
mod tests;
