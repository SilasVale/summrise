//! Which brokers a session talks to, and what it remembers about each.
//!
//! [`BrokerSet`] is the configured endpoints plus one in-memory health fact per
//! endpoint: a failure backs that endpoint off, and an outage never removes it.
//! [`register_everywhere`] and [`poll_requests`] fan one exchange out over the
//! set concurrently and record each answer; [`NoteDedupe`] is the bounded memory
//! that keeps a connect note carried by several brokers from being met twice.
//!
//! Health is a reachability fact, never presence: a broker that answers says
//! nothing about which devices are online, and nothing here is persisted.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use tokio::task::JoinSet;

use crate::rendezvous::{self, BrokerEndpoint, ConnectRequest, Rendezvous, RendezvousError};

use super::REQUEST_TTL_MS;

/// The first wait after one broker failure, and the cap. Consecutive failures
/// double the wait: 1 s, 2 s, 4 s, 8 s, 16 s, then 30 s.
const HEALTH_BACKOFF_BASE_MS: u64 = 1_000;
const HEALTH_BACKOFF_MAX_MS: u64 = 30_000;

/// How many seen connect notes the relay poll remembers, and for how long.
///
/// A note is carried by every broker the dialer could reach, so the same
/// `(requester, session)` arrives more than once. Two request ttls is past the
/// point where any copy can still be fresh.
pub(super) const NOTE_DEDUPE_CAP: usize = 256;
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
pub(super) fn should_log_failure(failures: u32) -> bool {
    failures.is_power_of_two()
}

/// The configured brokers and the liveness this session keeps for them.
///
/// Shared by the session, the refresh task and the relay poller. Health is one
/// in-memory fact per endpoint; it never removes an endpoint, and it is never
/// persisted.
#[derive(Clone)]
pub(super) struct BrokerSet {
    pub(super) endpoints: Vec<BrokerEndpoint>,
    health: Vec<Arc<Mutex<EndpointHealth>>>,
}

impl BrokerSet {
    pub(super) fn new(endpoints: Vec<BrokerEndpoint>) -> Self {
        let health = endpoints
            .iter()
            .map(|_| Arc::new(Mutex::new(EndpointHealth::default())))
            .collect();
        Self { endpoints, health }
    }

    pub(super) fn origin(&self, index: usize) -> String {
        // Keep the `#pin=` fragment: a request parses this URL again against the session trust,
        // and an HTTPS broker whose pin arrived only in the URL must still carry it there.
        self.endpoints[index].url()
    }

    /// The endpoints to try, in order: the healthy ones first, in configured
    /// order. An endpoint whose backoff has not expired is skipped while a
    /// healthy one exists; when every endpoint is backed off they are all
    /// tried again, because an outage is not a reason to stop trying.
    pub(super) fn attempt_order(&self, now_ms: u64) -> Vec<usize> {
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

    pub(super) fn record_success(&self, index: usize) {
        self.health[index]
            .lock()
            .expect("the health lock is held briefly")
            .record_success();
    }

    pub(super) fn record_failure(&self, index: usize, now_ms: u64) {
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
pub(super) async fn register_everywhere(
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
pub(super) async fn poll_requests(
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
pub(super) struct NoteDedupe {
    seen: VecDeque<(String, String, u64)>,
    keys: HashSet<(String, String)>,
}

impl NoteDedupe {
    pub(super) fn new() -> Self {
        Self {
            seen: VecDeque::new(),
            keys: HashSet::new(),
        }
    }

    /// Remember `request` and say whether this is the first copy.
    pub(super) fn admit(&mut self, request: &ConnectRequest, now_ms: u64) -> bool {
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
