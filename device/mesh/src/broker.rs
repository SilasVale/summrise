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

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

use crate::keys;
use crate::rendezvous::{
    poll_message, ConnectRequest, LookupResponse, Registration, RendezvousError, RequestsResponse,
    POLL_SKEW_MS,
};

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

/// The shape of every error this API returns, matching the device API's body.
#[derive(Debug, Serialize)]
struct ErrorBody {
    error: &'static str,
    detail: String,
}

type ApiError = (StatusCode, Json<ErrorBody>);

fn api_error(status: StatusCode, error: &'static str, detail: impl Into<String>) -> ApiError {
    (
        status,
        Json(ErrorBody {
            error,
            detail: detail.into(),
        }),
    )
}

fn not_found(detail: impl Into<String>) -> ApiError {
    api_error(StatusCode::NOT_FOUND, "unknown_peer", detail)
}

fn table_full(limit: usize) -> ApiError {
    api_error(
        StatusCode::TOO_MANY_REQUESTS,
        "table_full",
        format!("the broker already holds its maximum of {limit} registrations"),
    )
}

/// Whether `peer_id` is exactly one lowercase-hex Ed25519 public key.
///
/// The broker indexes by the string, so this is what makes the key canonical:
/// a case or whitespace variant is refused at the door instead of becoming a
/// second, unreachable entry for the same key. 64 characters is the hex
/// spelling of 32 bytes.
fn is_canonical_peer_id(peer_id: &str) -> bool {
    peer_id.len() == 64
        && peer_id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn malformed_peer_id(peer_id: &str) -> ApiError {
    api_error(
        StatusCode::BAD_REQUEST,
        "malformed_peer_id",
        format!("{peer_id:?} is not a peer id; it must be exactly 64 lowercase hex characters"),
    )
}

fn poisoned_table() -> ApiError {
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "broker_state",
        "the broker's registration table is poisoned",
    )
}

fn poisoned_inbox() -> ApiError {
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "broker_state",
        "the broker's connect-request inbox is poisoned",
    )
}

/// `GET /health` - liveness only.
///
/// It names the service and nothing else: no peer id, no registration count, no version of
/// the table. The proof that it cannot leak is `the_broker_health_route_never_names_a_peer_or_a_count`.
async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "v": 1, "service": "summrise-broker", "status": "ok" }))
}

/// `POST /register` — verify one registration and upsert it by peer id.
async fn register(
    State(broker): State<Broker>,
    body: Result<Json<Registration>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(registration) = body.map_err(|rejection| {
        api_error(
            StatusCode::BAD_REQUEST,
            "malformed_body",
            rejection.body_text(),
        )
    })?;
    if !is_canonical_peer_id(&registration.peer_id) {
        return Err(malformed_peer_id(&registration.peer_id));
    }
    registration.verify_self().map_err(|error| match error {
        RendezvousError::BadSignature => api_error(
            StatusCode::FORBIDDEN,
            "bad_signature",
            "the registration's signature does not verify",
        ),
        other => api_error(
            StatusCode::BAD_REQUEST,
            "malformed_registration",
            other.to_string(),
        ),
    })?;

    // THE PEER CHOOSES ITS TTL IN THE SIGNED BYTES, so the broker is the one that must refuse an
    // unreasonable one: a `u64::MAX` would hold a slot against every other peer for ever.
    if registration.ttl_ms > MAX_REGISTRATION_TTL_MS {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "ttl_too_long",
            format!(
                "ttl_ms {} exceeds the broker's maximum of {MAX_REGISTRATION_TTL_MS} ms",
                registration.ttl_ms
            ),
        ));
    }

    let mut table = broker.table.lock().map_err(|_| poisoned_table())?;
    // FRESHNESS IS THE BROKER'S. This used to sweep with the registering peer's own stamp, so a peer
    // whose clock was in the future evicted live entries; the receipt time removes the peer from the
    // question entirely.
    let now_ms = broker.now();
    table.retain(|_, entry| !entry.is_stale(now_ms));
    if !table.contains_key(&registration.peer_id) && table.len() >= broker.max_registrations {
        return Err(table_full(broker.max_registrations));
    }
    table.insert(
        registration.peer_id.clone(),
        Entry {
            registration,
            received_at_ms: now_ms,
        },
    );
    Ok(StatusCode::NO_CONTENT)
}

/// The clock the caller supplies. **IT IS REQUIRED BY THE WIRE AND IGNORED BY THE BROKER** — the name
/// keeps the parameter in the URL, and the leading underscore says the value is deliberately unused;
/// freshness comes from the broker's own clock (see the module docs).
#[derive(Debug, Deserialize)]
struct ClockQuery {
    #[serde(rename = "now_ms")]
    _now_ms: u64,
}

/// What a poll must carry: the timestamp it signed, and that signature.
#[derive(Debug, Deserialize)]
struct PollQuery {
    #[serde(rename = "now_ms")]
    now_ms: u64,
    sig: String,
}

/// `GET /lookup/:peer_id?now_ms=…` — the fresh candidates and their stamp.
async fn lookup(
    State(broker): State<Broker>,
    Path(peer_id): Path<String>,
    query: Result<Query<ClockQuery>, QueryRejection>,
) -> Result<Json<LookupResponse>, ApiError> {
    let Query(_query) = query.map_err(|rejection| {
        api_error(
            StatusCode::BAD_REQUEST,
            "malformed_query",
            rejection.body_text(),
        )
    })?;

    if !is_canonical_peer_id(&peer_id) {
        return Err(malformed_peer_id(&peer_id));
    }
    let mut table = broker.table.lock().map_err(|_| poisoned_table())?;
    // A lookup is where a stale entry would otherwise be hidden forever. The sweep uses the broker's
    // clock; the caller's `now_ms` cannot make another peer's registration disappear.
    table.retain(|_, entry| !entry.is_stale(broker.now()));
    let Some(entry) = table.get(&peer_id) else {
        return Err(not_found(format!("no registration for {peer_id}")));
    };
    Ok(Json(LookupResponse {
        issued_at_ms: entry.registration.issued_at_ms,
        candidates: entry.registration.candidates.clone(),
    }))
}

/// Drop expired notes, and empty queues, for EVERY target under the inbox lock.
///
/// The caps count what is stored; an expired note is not something a target can ever take, so it must
/// not hold a slot. Without this sweep a target that never polls again (or an attacker who filled
/// many queues and stopped) keeps the inbox full until the broker restarts: registration is cheap, so
/// that is a mesh-wide `429` for the cost of 4096 signed notes.
fn sweep_inbox(inbox: &mut HashMap<String, Vec<QueuedRequest>>, now_ms: u64) {
    inbox.retain(|_, queue| {
        queue.retain(|queued| !queued.is_expired(now_ms));
        !queue.is_empty()
    });
}

/// `POST /request/:target` — verify a connect request and leave it for its
/// target.
///
/// A request that names a target which never registered is a 404: there is no
/// serving session to hand it to, and the requester should treat the peer as
/// absent. The body's `target_id` must agree with the path, so one note cannot
/// be addressed to two peers.
async fn leave_request(
    State(broker): State<Broker>,
    Path(target): Path<String>,
    body: Result<Json<ConnectRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(request) = body.map_err(|rejection| {
        api_error(
            StatusCode::BAD_REQUEST,
            "malformed_body",
            rejection.body_text(),
        )
    })?;
    if !is_canonical_peer_id(&target) {
        return Err(malformed_peer_id(&target));
    }
    request.verify_self().map_err(|error| match error {
        RendezvousError::BadSignature => api_error(
            StatusCode::FORBIDDEN,
            "bad_signature",
            "the connect request's signature does not verify",
        ),
        other => api_error(
            StatusCode::BAD_REQUEST,
            "malformed_request",
            other.to_string(),
        ),
    })?;
    if request.target_id != target {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "malformed_request",
            "the connect request's target_id does not match the path",
        ));
    }

    let now_ms = broker.now();
    {
        let mut table = broker.table.lock().map_err(|_| poisoned_table())?;
        table.retain(|_, entry| !entry.is_stale(now_ms));
        if !table.contains_key(&target) {
            return Err(not_found(format!(
                "no registration for {target}; a peer that never registered is not awaiting a connect"
            )));
        }
    }

    // A SIGNED TTL IS NOT A PERMISSION. The same ceiling a registration gets: without it a request
    // signed with `u64::MAX` waits in the inbox for ever, and the target's next poll takes a note about a
    // rendezvous that cannot happen.
    if request.ttl_ms > MAX_REQUEST_TTL_MS {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "ttl_too_long",
            format!(
                "ttl_ms {} exceeds the broker's maximum of {MAX_REQUEST_TTL_MS} ms",
                request.ttl_ms
            ),
        ));
    }

    let mut inbox = broker.inbox.lock().map_err(|_| poisoned_inbox())?;
    // EXPIRED NOTES DO NOT HOLD SLOTS, in any queue: sweep every target, not just this one.
    sweep_inbox(&mut inbox, now_ms);
    // THE QUEUE IS BOUNDED BOTH WAYS. A per-target cap stops one target being buried; a total cap stops
    // an attacker who registered many targets from multiplying that per-target allowance into unbounded
    // memory. The counts are computed under the lock, so two simultaneous senders cannot both fit.
    let queued: usize = inbox.values().map(Vec::len).sum();
    let for_target = inbox.get(&target).map(Vec::len).unwrap_or(0);
    if for_target >= broker.max_requests_per_target {
        return Err(api_error(
            StatusCode::TOO_MANY_REQUESTS,
            "inbox_full",
            format!(
                "{target} already has {} waiting connect requests (its maximum); the queue is taken whole on the next poll",
                broker.max_requests_per_target
            ),
        ));
    }
    if queued >= broker.max_queued_requests {
        return Err(api_error(
            StatusCode::TOO_MANY_REQUESTS,
            "inbox_full",
            format!(
                "the broker already holds {} waiting connect requests (its maximum across every target)",
                broker.max_queued_requests
            ),
        ));
    }
    inbox.entry(target).or_default().push(QueuedRequest {
        request,
        received_at_ms: now_ms,
    });
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /requests/:target?now_ms=…` — hand the target its pending requests
/// once.
///
/// The queue is removed before it is filtered and answered, so two pollers
/// cannot both see the same note. Requests past their ttl are dropped rather
/// than returned; a registered peer with nothing waiting gets an empty list,
/// which is not an error.
async fn take_requests(
    State(broker): State<Broker>,
    Path(target): Path<String>,
    query: Result<Query<PollQuery>, QueryRejection>,
) -> Result<Json<RequestsResponse>, ApiError> {
    let Query(poll) = query.map_err(|rejection| {
        api_error(
            StatusCode::BAD_REQUEST,
            "malformed_query",
            rejection.body_text(),
        )
    })?;

    if !is_canonical_peer_id(&target) {
        return Err(malformed_peer_id(&target));
    }
    // **AN INBOX IS THE PEER'S OWN, AND A PUBLIC KEY IS NOT A CREDENTIAL.** The queue is drained by
    // whoever polls it, so without this check any client that can reach the broker could read another
    // peer's signed connect requests — and stop the relay fallback it was about to use — by naming
    // its key. The poll carries the target's signature, which only the target can produce.
    let now_ms = broker.now();
    // **SWEEP BEFORE THE 404.** A target whose registration lapsed can never poll again, so returning
    // early would leave its expired notes counting against the caps for the rest of their ttl. The
    // inbox lock is taken first; no path holds it and the table lock together, so the order is safe.
    let mut inbox = broker.inbox.lock().map_err(|_| poisoned_inbox())?;
    sweep_inbox(&mut inbox, now_ms);
    {
        let mut table = broker.table.lock().map_err(|_| poisoned_table())?;
        table.retain(|_, entry| !entry.is_stale(now_ms));
        if !table.contains_key(&target) {
            return Err(not_found(format!("no registration for {target}")));
        }
    }

    // The inbox is the peer's own; the check is here, after the 404, so an unknown id still answers
    // the same thing the public lookup does, and before the remove, so a stranger drains nothing.
    verify_poll(&target, &poll, now_ms)?;
    let waiting = inbox.remove(&target).unwrap_or_default();
    let requests = waiting
        .into_iter()
        .filter(|queued| !queued.is_expired(now_ms))
        .map(|queued| queued.request)
        .collect();
    Ok(Json(RequestsResponse { requests }))
}

/// Check a poll's signature and timestamp against the broker's own clock.
fn verify_poll(target: &str, poll: &PollQuery, broker_now_ms: u64) -> Result<(), ApiError> {
    let public = keys::hex_decode(target)
        .ok()
        .and_then(|bytes| <[u8; keys::PUBLIC_KEY_BYTES]>::try_from(bytes).ok())
        .ok_or_else(|| malformed_peer_id(target))?;
    let signature = keys::hex_decode(&poll.sig)
        .ok()
        .and_then(|bytes| <[u8; keys::SIGNATURE_BYTES]>::try_from(bytes).ok())
        .ok_or_else(|| unauthorized("the poll's signature is not hex Ed25519"))?;
    if poll.now_ms.abs_diff(broker_now_ms) > POLL_SKEW_MS {
        return Err(unauthorized(
            "the poll's timestamp is outside the clock window; sign a fresh one",
        ));
    }
    keys::verify(&public, &poll_message(target, poll.now_ms), &signature)
        .map_err(|_| unauthorized("the poll is not signed by the peer it names"))
}

fn unauthorized(detail: &str) -> ApiError {
    api_error(StatusCode::UNAUTHORIZED, "unauthorized", detail)
}

#[cfg(test)]
mod tests;
