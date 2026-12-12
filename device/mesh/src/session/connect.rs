//! The connect path: one dial from the session to a peer.
//!
//! [`MeshSession::connect`] walks the [`Path`] from the rendezvous lookup to a
//! direct punch or the relay fallback. [`Clock`] is the session's view of the
//! caller's clock, and [`Lookup`] / [`DirectAttempt`] are what those steps
//! produced. The decisions are `core`'s: this module feeds observations and
//! carries out the actions `Path` hands back.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use tokio::task::JoinSet;

use summrise_core::mesh::{Path, PathAction, PathEvent, PathState};

use super::channel::Transport;
use super::{
    Channel, MeshSession, PeerId, SessionError, MAX_CANDIDATES, MIN_CANDIDATE_SLICE_MS,
    STABLE_WINDOW_MS,
};
use crate::endpoint::{EndpointError, PeerSession};
use crate::hello::PublicKey;
use crate::keys::{self, Identity};
use crate::rendezvous::{self, Candidate, CandidateKind, RendezvousError};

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
pub(super) enum Lookup {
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
    pub(super) async fn lookup(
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
}

/// How long one candidate gets out of the punch budget still remaining.
///
/// Equal shares, with a [`MIN_CANDIDATE_SLICE_MS`] floor. The floor is not
/// capped by the remaining budget: when the path's punch timeout is shorter
/// than one second per candidate, the attempt runs past it rather than giving
/// a candidate less time than a QUIC handshake may need. The caller reports
/// the deadline to `Path` only after the last slice.
pub(super) fn candidate_slice_ms(remaining_ms: u64, candidates_left: usize) -> u64 {
    let left = u64::try_from(candidates_left).unwrap_or(u64::MAX).max(1);
    (remaining_ms / left).max(MIN_CANDIDATE_SLICE_MS)
}
