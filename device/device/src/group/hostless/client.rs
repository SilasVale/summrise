//! Peer transport for hostless membership/sync and slice-3 direct MCP frames.
//!
//! Every call is one `{"hostless":{op,params,id}}` request frame over a pinned mesh channel,
//! bounded by an explicit budget and refused before dialing when it could not fit one 1 MiB frame.
//!
//! **Dial policy (B0 — no per-call broker cliff):**
//! 1. Direct/bootstrap addresses from hints and cached broker candidates are tried **first**, with a
//!    seeded connect that skips the broker lookup (`connect_as_client_with_candidates`). A fresh
//!    candidate hit costs no lookup at all; a stale hit is still tried before any lookup.
//! 2. Only when no candidate opens a channel do we ask the broker, under a bound that covers the
//!    measured worst path ([`LOOKUP_BOUND_MS`], 8 s) instead of the rendezvous 5 s deadline. A 4 s
//!    lookup therefore still has a fresh punch budget, and a 6 s+ lookup is a named retryable
//!    timeout, never a silent `unreachable`.
//! 3. Broker answers are cached fresh for 15 s and kept as a stale fallback for 120 s (a slow or
//!    unavailable broker does not force a lookup while a cached candidate opens the channel).
//! 4. Independent calls run on a small pool of lazily joined client sessions, so one peer's dial or
//!    an Activity fanout does not serialize behind every other connect on the serving `DialHandle`.
//! 5. Once a channel exists and the request frame is sent, the call is never retried on another
//!    path: an answer timeout is `timeout` (retryable, may have run), a failed connect is
//!    `unreachable`/`no_peer_route` (retryable). Every refusal carries `retry_after_ms`.
//!
//! The transport is a trait so the node logic is tested in-process against fake peers with the
//! same envelope/dispatch code the mesh arm uses; the candidate planner/cache is unit-tested and
//! the real mesh path is covered by `tests/hostless_e2e.rs` and the client tests.

use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use summrise_mesh::frame::MAX_FRAME_BYTES;
use summrise_mesh::{Channel, Frame, Kind, MeshSession, RendezvousError, SessionError};

use super::protocol::{now_ms, parse_answer, request_envelope, PeerHint};
use super::HostlessError;

/// A boxed transport future; the trait stays object-safe for `Arc<dyn Transport>`.
pub type HostlessFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Value, HostlessError>> + Send + 'a>>;

/// How long a broker answer stays "fresh": no lookup is needed while candidates open channels.
pub const CANDIDATE_FRESH_MS: u64 = 15_000;
/// How long a broker answer is kept as a stale fallback while the broker is slow or unavailable.
pub const CANDIDATE_STALE_MS: u64 = 120_000;
/// Upper bound for one broker lookup. Covers the measured 2.3-3.2 s canary lookups and the 4 s
/// regression with a punch budget left; a 6 s+ lookup is named `timeout` (retryable), not 503.
pub const LOOKUP_BOUND_MS: u64 = 8_000;
/// How much of a call budget the candidate phase may spend before the bounded lookup fallback.
pub const DIRECT_PHASE_BOUND_MS: u64 = 3_500;
/// Minimum remaining budget that justifies starting a broker lookup.
pub const MIN_LOOKUP_MS: u64 = 400;
/// How many independent client sessions the pool may join for concurrent hostless dials.
pub const DIAL_POOL_SIZE: usize = 8;

/// How one node reaches a peer. Production uses [`MeshTransport`]; tests use an in-process fake.
pub trait Transport: Send + Sync {
    /// Send one hostless op to `peer` and return its `result` (or the peer's closed error).
    fn call<'a>(
        &'a self,
        peer: &'a str,
        op: &'a str,
        params: Value,
        budget_ms: u64,
    ) -> HostlessFuture<'a>;

    /// Teach the transport direct/bootstrap addresses learned from hints (untrusted; only used to
    /// seed an authenticated mesh dial, never to authorize). Default: no-op (fake transports).
    fn seed_hints(&self, _hints: &[PeerHint]) {}

    /// Open one long-lived hostless stream to `peer`: send the request frame and return the open
    /// channel without waiting for an answer. The caller reads `Kind::Stream` frames (or one
    /// `Kind::Res` refusal) itself. The default refuses (fake and unary-only transports).
    fn open_stream<'a>(
        &'a self,
        _peer: &'a str,
        _op: &'a str,
        _params: Value,
        _budget_ms: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Channel, HostlessError>> + Send + 'a>> {
        Box::pin(async {
            Err(HostlessError::new(
                "stream_unavailable",
                "this transport does not support long-lived streams",
            ))
        })
    }
}

static NEXT_FRAME_ID: AtomicU64 = AtomicU64::new(1);

fn next_frame_id() -> u64 {
    NEXT_FRAME_ID.fetch_add(1, Ordering::Relaxed)
}

/// The serialized mesh frame size of one hostless request (conservative: uses `u64::MAX` id).
pub fn request_frame_bytes(op: &str, params: &Value) -> usize {
    let frame = Frame {
        kind: Kind::Req,
        id: u64::MAX,
        payload: request_envelope(op, params.clone(), u64::MAX),
    };
    serde_json::to_vec(&frame)
        .map(|encoded| encoded.len())
        .unwrap_or(usize::MAX)
}

/// Whether a raw payload can ride one mesh frame.
pub fn payload_fits_frame(payload: &Value) -> bool {
    serde_json::to_vec(payload)
        .map(|encoded| encoded.len() <= MAX_FRAME_BYTES)
        .unwrap_or(false)
}

// ── Candidate cache and dial plan ───────────────────────────────────────────────────────────

/// A cached broker answer with its freshness window.
#[derive(Clone, Debug)]
struct BrokerCandidates {
    addresses: Vec<SocketAddr>,
    fresh_until_ms: u64,
    stale_until_ms: u64,
}

#[derive(Default)]
struct CacheState {
    /// Direct/bootstrap addresses parsed from hints. Untrusted navigation data; always tried first.
    direct: HashMap<String, Vec<SocketAddr>>,
    /// Last non-empty broker answer per peer (fresh 15 s, stale fallback 120 s).
    broker: HashMap<String, BrokerCandidates>,
}

/// Per-peer candidate cache shared by the hostless node and its transport. Pure, lock-scoped state;
/// no network calls here, so the freshness/staleness policy is unit-testable.
#[derive(Default)]
pub struct CandidateCache {
    state: Mutex<CacheState>,
}

/// One step of the dial plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialStep {
    /// Try these UDP candidates without a broker lookup. `fresh` says the broker answer is inside
    /// its freshness window (a success needs no refresh).
    Candidates {
        addrs: Vec<SocketAddr>,
        fresh: bool,
        bound_ms: u64,
    },
    /// Ask the broker for candidates, bounded by `bound_ms` (never the per-call 3 s/5 s cliff).
    Lookup { bound_ms: u64 },
}

impl CandidateCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CacheState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Learn direct/bootstrap addresses from hints. Invalid or non-literal addresses are ignored.
    pub fn seed_hints(&self, hints: &[PeerHint]) {
        let mut state = self.lock();
        for hint in hints {
            let parsed: Vec<SocketAddr> = hint
                .addresses
                .iter()
                .filter_map(|address| parse_candidate(address))
                .collect();
            if parsed.is_empty() {
                continue;
            }
            let entry = state.direct.entry(hint.id.clone()).or_default();
            for address in parsed {
                if entry.len() >= 8 {
                    break;
                }
                if !entry.contains(&address) {
                    entry.push(address);
                }
            }
        }
        if state.direct.len() > 64 {
            state.direct.clear();
        }
    }

    /// All candidates to try before a lookup plus whether the broker answer is fresh.
    pub fn candidates(&self, peer: &str, now_ms: u64) -> (Vec<SocketAddr>, Vec<SocketAddr>, bool) {
        let state = self.lock();
        let direct = state.direct.get(peer).cloned().unwrap_or_default();
        match state.broker.get(peer) {
            Some(cached) if now_ms <= cached.stale_until_ms => {
                let fresh = now_ms <= cached.fresh_until_ms;
                let mut addresses = direct.clone();
                for address in &cached.addresses {
                    if !addresses.contains(address) {
                        addresses.push(*address);
                    }
                }
                let broker_only: Vec<SocketAddr> = cached
                    .addresses
                    .iter()
                    .copied()
                    .filter(|address| !direct.contains(address))
                    .collect();
                (addresses, broker_only, fresh)
            }
            _ => (direct, Vec::new(), false),
        }
    }

    /// Store a non-empty broker answer: fresh for 15 s, stale fallback for 120 s. An empty answer is
    /// never cached (it would turn a transient 404 into a 120 s blind spot).
    pub fn store_broker(&self, peer: &str, addresses: &[SocketAddr], now_ms: u64) {
        if addresses.is_empty() {
            return;
        }
        let mut state = self.lock();
        if state.broker.len() > 256 {
            state
                .broker
                .retain(|_, cached| now_ms <= cached.stale_until_ms);
        }
        state.broker.insert(
            peer.to_owned(),
            BrokerCandidates {
                addresses: addresses.iter().copied().take(16).collect(),
                fresh_until_ms: now_ms.saturating_add(CANDIDATE_FRESH_MS),
                stale_until_ms: now_ms.saturating_add(CANDIDATE_STALE_MS),
            },
        );
    }

    /// Refresh the freshness window after a channel opened through candidates (or after a
    /// successful broker lookup).
    pub fn record_success(&self, peer: &str, now_ms: u64, refresh_broker: bool) {
        let mut state = self.lock();
        if let Some(cached) = state.broker.get_mut(peer) {
            cached.fresh_until_ms = now_ms.saturating_add(CANDIDATE_FRESH_MS);
            cached.stale_until_ms = now_ms.saturating_add(CANDIDATE_STALE_MS);
            return;
        }
        if refresh_broker {
            // No broker answer to refresh; the next call still tries direct hints first.
        }
    }
}

fn dedupe_addresses(addresses: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    for address in addresses {
        if !out.contains(&address) && out.len() < 16 {
            out.push(address);
        }
    }
    out
}

/// Plan one peer call: candidates first (seeded connect, no lookup), then a bounded broker lookup
/// when the budget still allows one. Pure function over the cache and clock; `dial_via_pool` runs
/// exactly these steps.
pub fn plan_dial(cache: &CandidateCache, peer: &str, now_ms: u64, budget_ms: u64) -> Vec<DialStep> {
    let budget = budget_ms.max(100);
    let (combined, broker_only, fresh) = cache.candidates(peer, now_ms);
    let combined = dedupe_addresses(combined);
    let mut steps = Vec::new();
    let mut remaining = budget;
    if !combined.is_empty() {
        let candidate_bound = (budget.saturating_mul(2) / 5)
            .clamp(250, DIRECT_PHASE_BOUND_MS)
            .min(budget.saturating_sub(MIN_LOOKUP_MS).max(250));
        steps.push(DialStep::Candidates {
            addrs: combined,
            fresh: fresh && !broker_only.is_empty(),
            bound_ms: candidate_bound,
        });
        remaining = remaining.saturating_sub(candidate_bound);
    }
    if remaining >= MIN_LOOKUP_MS {
        steps.push(DialStep::Lookup {
            bound_ms: remaining.min(LOOKUP_BOUND_MS),
        });
    }
    steps
}

/// Parse one hint address into a UDP socket address. Only literal `ip:port` / `udp://ip:port`
/// forms are accepted: hints are untrusted text and must never trigger DNS.
fn parse_candidate(text: &str) -> Option<SocketAddr> {
    let trimmed = text.trim();
    let trimmed = trimmed
        .strip_prefix("udp://")
        .or_else(|| trimmed.strip_prefix("UDP://"))
        .unwrap_or(trimmed);
    trimmed.parse::<SocketAddr>().ok()
}

// ── Error mapping (named, retryable, never a silent 503) ────────────────────────────────────

fn timeout_error(message: impl Into<String>) -> HostlessError {
    HostlessError::new("timeout", message).with_retry_after_ms(1_000)
}

fn unreachable_error(message: impl Into<String>) -> HostlessError {
    HostlessError::new("unreachable", message).with_retry_after_ms(1_500)
}

fn no_route_error() -> HostlessError {
    HostlessError::new(
        "no_peer_route",
        "this device has no mesh route to peers (no broker configured or the mesh is not joined)",
    )
    .with_retry_after_ms(2_000)
}

fn map_session_error(error: &SessionError) -> HostlessError {
    match error {
        SessionError::UnknownPeer(_) => unreachable_error(
            "the peer is not currently registered with the broker (offline or not yet synced)",
        ),
        SessionError::Rendezvous(RendezvousError::Timeout) => {
            timeout_error("the broker lookup did not finish within the bounded wait; retry")
        }
        SessionError::RelayUnavailable => {
            unreachable_error("no direct path opened and no relay floor is configured")
        }
        SessionError::RelayTimeout | SessionError::RequestExpired => {
            timeout_error("the relay path did not open within the bounded wait")
        }
        SessionError::Exhausted => {
            unreachable_error("the peer could not be reached after bounded retries")
        }
        SessionError::SamePeer => {
            HostlessError::new("invalid_request", "a device cannot dial itself")
        }
        other => unreachable_error(short_reason(other)),
    }
}

fn remaining_ms(deadline: Instant) -> u64 {
    deadline
        .saturating_duration_since(Instant::now())
        .as_millis()
        .min(u64::MAX as u128) as u64
}

async fn send_and_recv(
    channel: &mut Channel,
    payload: Value,
    budget_ms: u64,
) -> Result<Value, HostlessError> {
    // A response must echo both the mesh frame id and the hostless envelope's op/id. A mismatched
    // answer is a protocol error (never silently accepted as this request's result): concurrent
    // callers on pooled sessions and stale/alien answers cannot be confused.
    let request_inner = payload
        .get(super::protocol::HOSTLESS_KEY)
        .and_then(Value::as_object);
    let request_op = request_inner
        .and_then(|inner| inner.get("op"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let request_id = request_inner
        .and_then(|inner| inner.get("id"))
        .and_then(Value::as_u64);
    let frame = Frame {
        kind: Kind::Req,
        id: next_frame_id(),
        payload,
    };
    let frame_id = frame.id;
    let work = async {
        channel
            .send_frame(&frame)
            .await
            .map_err(|error| map_session_error(&error))?;
        let answer = channel
            .recv_frame()
            .await
            .map_err(|error| map_session_error(&error))?;
        if answer.kind != Kind::Res || answer.id != frame_id {
            return Err(HostlessError::new(
                "protocol_error",
                "the peer answered with a frame that is not the response to this request",
            ));
        }
        if let Some(inner) = answer
            .payload
            .get(super::protocol::HOSTLESS_KEY)
            .and_then(Value::as_object)
        {
            let answer_op = inner.get("op").and_then(Value::as_str);
            let answer_id = inner.get("id").and_then(Value::as_u64);
            if request_op.as_deref() != answer_op || request_id != answer_id {
                return Err(HostlessError::new(
                    "protocol_error",
                    "the peer's answer did not echo this request's op and id",
                ));
            }
        }
        parse_answer(&answer.payload)
    };
    match tokio::time::timeout(Duration::from_millis(budget_ms.max(100)), work).await {
        Ok(result) => result,
        Err(_) => Err(timeout_error(
            "the peer did not answer within the bounded wait; the request may still be running",
        )),
    }
}

/// Send one hostless request frame on an already-open channel without waiting for an answer: the
/// open half of a long-lived stream (`observe.follow`).
async fn send_open_frame(channel: &mut Channel, payload: Value) -> Result<(), HostlessError> {
    let frame = Frame {
        kind: Kind::Req,
        id: next_frame_id(),
        payload,
    };
    channel
        .send_frame(&frame)
        .await
        .map_err(|error| map_session_error(&error))
}

// ── Session pool (independent concurrent dials) ─────────────────────────────────────────────

struct SessionPool {
    permits: Arc<tokio::sync::Semaphore>,
    idle: tokio::sync::Mutex<Vec<MeshSession>>,
}

impl SessionPool {
    fn new(size: usize) -> Self {
        Self {
            permits: Arc::new(tokio::sync::Semaphore::new(size.max(1))),
            idle: tokio::sync::Mutex::new(Vec::new()),
        }
    }

    async fn acquire(
        &self,
        link: &crate::mesh::MeshLink,
    ) -> Result<(tokio::sync::OwnedSemaphorePermit, MeshSession), HostlessError> {
        let permit = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(|_| unreachable_error("the hostless dial pool is closed"))?;
        let existing = self.idle.lock().await.pop();
        let session = match existing {
            Some(session) => session,
            // A client-only join: the pool's sessions dial out and look peers up, but they must
            // not publish a registration. The broker indexes by peer id, so a registered second
            // session would overwrite the device's served endpoint (`mesh::run`) with a port no
            // serve loop answers on, and every peer lookup for this device would time out.
            None => link
                .join_client()
                .await
                .map_err(|error| unreachable_error(format!("could not join the mesh: {error}")))?,
        };
        Ok((permit, session))
    }

    async fn release(&self, session: MeshSession, permit: tokio::sync::OwnedSemaphorePermit) {
        {
            let mut idle = self.idle.lock().await;
            if idle.len() < DIAL_POOL_SIZE {
                idle.push(session);
            }
        }
        drop(permit);
    }
}

// ── Transport implementation ────────────────────────────────────────────────────────────────

/// The production transport: cached/seeded direct dials on a small session pool, with the serving
/// session's `DialSlot` kept as a fallback for processes without a link (tests) and as the shared
/// handle slice 3 may also use.
#[derive(Clone)]
pub struct MeshTransport {
    dial: crate::mesh::DialSlot,
    link: Option<crate::mesh::MeshLink>,
    cache: Arc<CandidateCache>,
    pool: Arc<SessionPool>,
}

impl MeshTransport {
    /// Wrap only the process's serving-session dial slot (no link: the first lookup path is used).
    pub fn new(dial: crate::mesh::DialSlot) -> Self {
        Self {
            dial,
            link: None,
            cache: Arc::new(CandidateCache::new()),
            pool: Arc::new(SessionPool::new(DIAL_POOL_SIZE)),
        }
    }

    /// Production constructor: the mesh link (for the lazily joined client-only dial pool and
    /// bounded broker lookups) plus the serving-session dial slot.
    pub fn from_link(link: crate::mesh::MeshLink, dial: crate::mesh::DialSlot) -> Self {
        Self {
            dial,
            link: Some(link),
            cache: Arc::new(CandidateCache::new()),
            pool: Arc::new(SessionPool::new(DIAL_POOL_SIZE)),
        }
    }

    /// Send one already-built hostless payload to `peer` with the cached/seeded dial policy.
    pub async fn dial_payload(
        &self,
        peer: &str,
        payload: Value,
        budget: Duration,
    ) -> Result<Value, HostlessError> {
        if !payload_fits_frame(&payload) {
            return Err(HostlessError::new(
                "payload_too_large",
                "the request is larger than the 1 MiB mesh frame limit",
            ));
        }
        let budget_ms = u64::try_from(budget.as_millis())
            .unwrap_or(u64::MAX)
            .max(100);
        match &self.link {
            Some(link) => self.dial_via_pool(link, peer, payload, budget_ms).await,
            None => {
                // No link: use the serving session through DialHandle, still bounded and named.
                let started = Instant::now();
                let deadline = started + Duration::from_millis(budget_ms);
                let (_, handle) = self.dial.snapshot();
                let Some(handle) = handle else {
                    return Err(no_route_error());
                };
                let peer = peer.to_owned();
                let now = now_ms();
                let remaining = remaining_ms(deadline);
                let connect = handle.connect_as_client(&peer, now);
                let mut channel =
                    match tokio::time::timeout(Duration::from_millis(remaining), connect).await {
                        Ok(Ok(channel)) => channel,
                        Ok(Err(error)) => return Err(map_session_error(&error)),
                        Err(_) => {
                            return Err(timeout_error(
                                "the peer connect did not finish within the bounded wait",
                            ))
                        }
                    };
                let remaining = remaining_ms(deadline);
                send_and_recv(&mut channel, payload, remaining.max(100)).await
            }
        }
    }

    async fn dial_via_pool(
        &self,
        link: &crate::mesh::MeshLink,
        peer: &str,
        payload: Value,
        budget_ms: u64,
    ) -> Result<Value, HostlessError> {
        let deadline = Instant::now() + Duration::from_millis(budget_ms.max(100));
        let start_now = now_ms();
        let steps = plan_dial(&self.cache, peer, start_now, budget_ms);
        if steps.is_empty() {
            return Err(no_route_error());
        }
        let (permit, mut session) = self.pool.acquire(link).await?;
        let mut candidate_error: Option<HostlessError> = None;
        let mut last_error: Option<HostlessError> = None;
        let result = 'dial: {
            for step in steps {
                match step {
                    DialStep::Candidates {
                        addrs,
                        fresh,
                        bound_ms,
                    } => {
                        let remaining = remaining_ms(deadline);
                        if remaining < 100 {
                            last_error = Some(timeout_error(
                                "the call budget ran out before the peer dial",
                            ));
                            break 'dial Err(last_error.take().unwrap());
                        }
                        let bound = bound_ms.min(remaining);
                        let connect_now = now_ms();
                        let connect = session.connect_as_client_with_candidates(
                            peer,
                            connect_now,
                            addrs.clone(),
                        );
                        match tokio::time::timeout(Duration::from_millis(bound), connect).await {
                            Ok(Ok(mut channel)) => {
                                self.cache.record_success(peer, now_ms(), fresh);
                                let remaining = remaining_ms(deadline);
                                break 'dial send_and_recv(
                                    &mut channel,
                                    payload,
                                    remaining.max(100),
                                )
                                .await;
                            }
                            Ok(Err(error)) => {
                                let mapped = map_session_error(&error);
                                candidate_error = Some(mapped.clone());
                                last_error = Some(mapped);
                            }
                            Err(_) => {
                                let mapped = timeout_error(
                                    "the cached peer candidate did not open a channel within the bounded wait",
                                );
                                candidate_error = Some(mapped.clone());
                                last_error = Some(mapped);
                            }
                        }
                    }
                    DialStep::Lookup { bound_ms } => {
                        let remaining = remaining_ms(deadline);
                        if remaining < MIN_LOOKUP_MS {
                            break 'dial Err(last_error.unwrap_or_else(|| {
                                timeout_error("the call budget ran out before the peer lookup")
                            }));
                        }
                        let bound = bound_ms.min(remaining);
                        match tokio::time::timeout(
                            Duration::from_millis(bound),
                            session.lookup_candidates(peer, now_ms(), bound),
                        )
                        .await
                        {
                            Ok(Ok(Some(found))) if !found.is_empty() => {
                                self.cache.store_broker(peer, &found, now_ms());
                                let remaining = remaining_ms(deadline);
                                if remaining < 100 {
                                    last_error = Some(timeout_error(
                                        "the call budget ran out before the peer punch",
                                    ));
                                    break 'dial Err(last_error.take().unwrap());
                                }
                                let connect = session.connect_as_client_with_candidates(
                                    peer,
                                    now_ms(),
                                    found.clone(),
                                );
                                let connect_bound = remaining.min(protocol_punch_bound_ms());
                                match tokio::time::timeout(
                                    Duration::from_millis(connect_bound),
                                    connect,
                                )
                                .await
                                {
                                    Ok(Ok(mut channel)) => {
                                        self.cache.record_success(peer, now_ms(), true);
                                        let remaining = remaining_ms(deadline);
                                        break 'dial send_and_recv(
                                            &mut channel,
                                            payload,
                                            remaining.max(100),
                                        )
                                        .await;
                                    }
                                    Ok(Err(error)) => {
                                        last_error = Some(map_session_error(&error));
                                        break 'dial Err(last_error.take().unwrap());
                                    }
                                    Err(_) => {
                                        last_error = Some(timeout_error(
                                            "the peer did not complete the direct handshake within the bounded wait",
                                        ));
                                        break 'dial Err(last_error.take().unwrap());
                                    }
                                }
                            }
                            Ok(Ok(Some(_))) => {
                                last_error = Some(unreachable_error(
                                    "the broker returned no usable candidate for this peer",
                                ));
                                break 'dial Err(last_error.take().unwrap());
                            }
                            Ok(Ok(None)) => {
                                last_error = Some(timeout_error(
                                    "the broker lookup did not finish within the bounded wait; retry",
                                ));
                                break 'dial Err(last_error.take().unwrap());
                            }
                            Ok(Err(error)) => {
                                last_error = Some(map_session_error(&error));
                                break 'dial Err(last_error.take().unwrap());
                            }
                            Err(_) => {
                                last_error = Some(timeout_error(
                                    "the broker lookup did not finish within the bounded wait; retry",
                                ));
                                break 'dial Err(last_error.take().unwrap());
                            }
                        }
                    }
                }
            }
            Err(last_error
                .or(candidate_error)
                .unwrap_or_else(|| unreachable_error("the peer could not be reached")))
        };
        self.pool.release(session, permit).await;
        result
    }

    /// Open one channel to `peer` with the same cached/seeded dial policy as [`Self::dial_via_pool`]
    /// and send the request frame, returning the open channel for a long-lived stream.
    async fn open_via_pool(
        &self,
        link: &crate::mesh::MeshLink,
        peer: &str,
        payload: Value,
        budget_ms: u64,
    ) -> Result<Channel, HostlessError> {
        let deadline = Instant::now() + Duration::from_millis(budget_ms.max(100));
        let start_now = now_ms();
        let steps = plan_dial(&self.cache, peer, start_now, budget_ms);
        if steps.is_empty() {
            return Err(no_route_error());
        }
        let (permit, mut session) = self.pool.acquire(link).await?;
        let mut candidate_error: Option<HostlessError> = None;
        let mut last_error: Option<HostlessError> = None;
        let result: Result<Channel, HostlessError> = 'dial: {
            for step in steps {
                match step {
                    DialStep::Candidates {
                        addrs,
                        fresh,
                        bound_ms,
                    } => {
                        let remaining = remaining_ms(deadline);
                        if remaining < 100 {
                            break 'dial Err(timeout_error(
                                "the call budget ran out before the peer dial",
                            ));
                        }
                        let bound = bound_ms.min(remaining);
                        let connect = session.connect_as_client_with_candidates(
                            peer,
                            now_ms(),
                            addrs.clone(),
                        );
                        match tokio::time::timeout(Duration::from_millis(bound), connect).await {
                            Ok(Ok(mut channel)) => {
                                self.cache.record_success(peer, now_ms(), fresh);
                                if let Err(error) =
                                    send_open_frame(&mut channel, payload.clone()).await
                                {
                                    break 'dial Err(error);
                                }
                                break 'dial Ok(channel);
                            }
                            Ok(Err(error)) => {
                                let mapped = map_session_error(&error);
                                candidate_error = Some(mapped.clone());
                                last_error = Some(mapped);
                            }
                            Err(_) => {
                                let mapped = timeout_error(
                                    "the cached peer candidate did not open a channel within the bounded wait",
                                );
                                candidate_error = Some(mapped.clone());
                                last_error = Some(mapped);
                            }
                        }
                    }
                    DialStep::Lookup { bound_ms } => {
                        let remaining = remaining_ms(deadline);
                        if remaining < MIN_LOOKUP_MS {
                            break 'dial Err(last_error.unwrap_or_else(|| {
                                timeout_error("the call budget ran out before the peer lookup")
                            }));
                        }
                        let bound = bound_ms.min(remaining);
                        match tokio::time::timeout(
                            Duration::from_millis(bound),
                            session.lookup_candidates(peer, now_ms(), bound),
                        )
                        .await
                        {
                            Ok(Ok(Some(found))) if !found.is_empty() => {
                                self.cache.store_broker(peer, &found, now_ms());
                                let remaining = remaining_ms(deadline);
                                if remaining < 100 {
                                    break 'dial Err(timeout_error(
                                        "the call budget ran out before the peer punch",
                                    ));
                                }
                                let connect = session.connect_as_client_with_candidates(
                                    peer,
                                    now_ms(),
                                    found.clone(),
                                );
                                let connect_bound = remaining.min(protocol_punch_bound_ms());
                                match tokio::time::timeout(
                                    Duration::from_millis(connect_bound),
                                    connect,
                                )
                                .await
                                {
                                    Ok(Ok(mut channel)) => {
                                        self.cache.record_success(peer, now_ms(), true);
                                        if let Err(error) =
                                            send_open_frame(&mut channel, payload.clone()).await
                                        {
                                            break 'dial Err(error);
                                        }
                                        break 'dial Ok(channel);
                                    }
                                    Ok(Err(error)) => {
                                        last_error = Some(map_session_error(&error));
                                        break 'dial Err(last_error.take().unwrap());
                                    }
                                    Err(_) => {
                                        last_error = Some(timeout_error(
                                            "the peer did not complete the direct handshake within the bounded wait",
                                        ));
                                        break 'dial Err(last_error.take().unwrap());
                                    }
                                }
                            }
                            Ok(Ok(Some(_))) => {
                                last_error = Some(unreachable_error(
                                    "the broker returned no usable candidate for this peer",
                                ));
                                break 'dial Err(last_error.take().unwrap());
                            }
                            Ok(Ok(None)) => {
                                last_error = Some(timeout_error(
                                    "the broker lookup did not finish within the bounded wait; retry",
                                ));
                                break 'dial Err(last_error.take().unwrap());
                            }
                            Ok(Err(error)) => {
                                last_error = Some(map_session_error(&error));
                                break 'dial Err(last_error.take().unwrap());
                            }
                            Err(_) => {
                                last_error = Some(timeout_error(
                                    "the broker lookup did not finish within the bounded wait; retry",
                                ));
                                break 'dial Err(last_error.take().unwrap());
                            }
                        }
                    }
                }
            }
            Err(last_error
                .or(candidate_error)
                .unwrap_or_else(|| unreachable_error("the peer could not be reached")))
        };
        self.pool.release(session, permit).await;
        result
    }
}

/// Punch/handshake budget used after a broker lookup: the mesh default `PUNCH_TIMEOUT_MS` (5 s).
fn protocol_punch_bound_ms() -> u64 {
    5_000
}

impl Transport for MeshTransport {
    fn call<'a>(
        &'a self,
        peer: &'a str,
        op: &'a str,
        params: Value,
        budget_ms: u64,
    ) -> HostlessFuture<'a> {
        let peer = peer.to_owned();
        let op = op.to_owned();
        let transport = self.clone();
        Box::pin(async move {
            let id = next_frame_id();
            let payload = request_envelope(&op, params, id);
            transport
                .dial_payload(&peer, payload, Duration::from_millis(budget_ms.max(100)))
                .await
        })
    }

    fn seed_hints(&self, hints: &[PeerHint]) {
        self.cache.seed_hints(hints);
    }

    fn open_stream<'a>(
        &'a self,
        peer: &'a str,
        op: &'a str,
        params: Value,
        budget_ms: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Channel, HostlessError>> + Send + 'a>> {
        let peer = peer.to_owned();
        let op = op.to_owned();
        let transport = self.clone();
        Box::pin(async move {
            let id = next_frame_id();
            let payload = request_envelope(&op, params, id);
            if !payload_fits_frame(&payload) {
                return Err(HostlessError::new(
                    "payload_too_large",
                    "the request is larger than the 1 MiB mesh frame limit",
                ));
            }
            let budget_ms = budget_ms.max(100);
            match &transport.link {
                Some(link) => {
                    transport
                        .open_via_pool(link, &peer, payload, budget_ms)
                        .await
                }
                None => {
                    let deadline = Instant::now() + Duration::from_millis(budget_ms);
                    let (_, handle) = transport.dial.snapshot();
                    let Some(handle) = handle else {
                        return Err(no_route_error());
                    };
                    let connect = handle.connect_as_client(&peer, now_ms());
                    let mut channel = match tokio::time::timeout(
                        Duration::from_millis(remaining_ms(deadline)),
                        connect,
                    )
                    .await
                    {
                        Ok(Ok(channel)) => channel,
                        Ok(Err(error)) => return Err(map_session_error(&error)),
                        Err(_) => {
                            return Err(timeout_error(
                                "the peer connect did not finish within the bounded wait",
                            ))
                        }
                    };
                    send_open_frame(&mut channel, payload).await?;
                    Ok(channel)
                }
            }
        })
    }
}

fn short_reason(reason: impl std::fmt::Display) -> String {
    let text = reason.to_string();
    let mut short: String = text.chars().take(160).collect();
    if text.chars().count() > 160 {
        short.push('…');
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(id: &str, addresses: &[&str]) -> PeerHint {
        PeerHint {
            id: id.to_owned(),
            name: None,
            addresses: addresses
                .iter()
                .map(|address| (*address).to_owned())
                .collect(),
            broker: None,
        }
    }

    #[test]
    fn candidate_plan_tries_direct_and_cached_before_any_lookup() {
        let cache = CandidateCache::new();
        let peer = "aa";
        let direct: SocketAddr = "127.0.0.1:4001".parse().unwrap();
        let broker: SocketAddr = "127.0.0.1:4002".parse().unwrap();
        cache.seed_hints(&[hint(peer, &["udp://127.0.0.1:4001"])]);
        cache.store_broker(peer, &[broker], 1_000);
        let steps = plan_dial(&cache, peer, 2_000, 10_000);
        assert_eq!(
            steps.len(),
            2,
            "candidates then bounded lookup fallback: {steps:?}"
        );
        match &steps[0] {
            DialStep::Candidates {
                addrs,
                fresh,
                bound_ms,
            } => {
                assert_eq!(addrs, &vec![direct, broker]);
                assert!(*fresh);
                assert_eq!(*bound_ms, 3_500);
            }
            other => panic!("first step must be candidates: {other:?}"),
        }
        match &steps[1] {
            DialStep::Lookup { bound_ms } => assert_eq!(*bound_ms, 6_500),
            other => panic!("second step must be the bounded lookup: {other:?}"),
        }
    }

    #[test]
    fn candidate_plan_has_no_candidates_without_hints_or_cache() {
        let cache = CandidateCache::new();
        let steps = plan_dial(&cache, "bb", 1_000, 10_000);
        assert_eq!(steps, vec![DialStep::Lookup { bound_ms: 8_000 }]);
    }

    #[test]
    fn slow_or_unavailable_broker_keeps_stale_candidates_and_never_caches_empty() {
        let cache = CandidateCache::new();
        let peer = "cc";
        let broker: SocketAddr = "127.0.0.1:4100".parse().unwrap();
        cache.store_broker(peer, &[broker], 10_000);
        // 20 s later: broker fresh window expired, stale fallback still present.
        let (all, broker_only, fresh) = cache.candidates(peer, 30_000);
        assert_eq!(all, vec![broker]);
        assert_eq!(broker_only, vec![broker]);
        assert!(!fresh);
        // A slow broker that never answered leaves the stale candidate available for the plan.
        let steps = plan_dial(&cache, peer, 30_000, 8_000);
        assert!(
            matches!(&steps[0], DialStep::Candidates { addrs, fresh: false, .. } if addrs == &vec![broker])
        );
        // Empty answers are never cached.
        cache.store_broker("dd", &[], 30_000);
        assert!(cache.candidates("dd", 30_001).0.is_empty());
        // Past 120 s the stale fallback is gone and a lookup is the only step.
        let steps = plan_dial(&cache, peer, 131_000, 8_000);
        assert_eq!(steps, vec![DialStep::Lookup { bound_ms: 8_000 }]);
        // Re-seeding direct hints keeps direct candidates even after the broker cache is gone.
        cache.seed_hints(&[hint(peer, &["127.0.0.1:4101"])]);
        let steps = plan_dial(&cache, peer, 131_000, 8_000);
        assert!(
            matches!(&steps[0], DialStep::Candidates { addrs, fresh: false, .. } if addrs == &vec!["127.0.0.1:4101".parse().unwrap()])
        );
    }

    #[test]
    fn lookup_bound_is_not_the_five_second_rendezvous_cliff() {
        // The bounded lookup must cover a 4-6 s broker answer; the ring deadline is 5 s.
        let cache = CandidateCache::new();
        let steps = plan_dial(&cache, "ee", 0, 10_000);
        match &steps[0] {
            DialStep::Lookup { bound_ms } => {
                assert!(
                    *bound_ms >= 6_000,
                    "lookup bound {bound_ms} must cover measured slow lookups"
                );
                assert_eq!(*bound_ms, LOOKUP_BOUND_MS);
            }
            other => panic!("expected lookup: {other:?}"),
        }
    }

    #[test]
    fn candidate_parser_accepts_literals_only() {
        assert_eq!(
            parse_candidate("udp://127.0.0.1:5000"),
            Some("127.0.0.1:5000".parse().unwrap())
        );
        assert_eq!(
            parse_candidate("127.0.0.1:5000"),
            Some("127.0.0.1:5000".parse().unwrap())
        );
        assert_eq!(
            parse_candidate("example.invalid:5000"),
            None,
            "no DNS from untrusted hints"
        );
        assert_eq!(parse_candidate("broker://example.invalid"), None);
        assert_eq!(parse_candidate(""), None);
    }

    #[test]
    fn session_pool_limits_concurrent_dials() {
        // Pure permit check: the pool is sized for parallel fanout, not one mutex.
        let pool = SessionPool::new(DIAL_POOL_SIZE);
        let available = pool.permits.available_permits();
        assert_eq!(available, DIAL_POOL_SIZE);
        const {
            assert!(DIAL_POOL_SIZE >= 8, "16-peer fanout needs real concurrency");
        }
    }
}
