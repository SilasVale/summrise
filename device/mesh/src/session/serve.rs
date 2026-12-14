//! The serve half's admission and relay-meeting helpers.
//!
//! [`ServeHalf`](super::ServeHalf) admits a served session through
//! [`take_session_slot`] whether the peer dialled directly or arrived on the
//! relay inbox, meets one pasted connect request at the relay, and drops the
//! poller task when the serve future ends. Pure move from `session.rs`:
//! bodies unchanged, visibility widened to `pub(super)` for `channel.rs`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use super::channel::Transport;
use super::{Channel, RELAY_PATIENCE};
use crate::hello::PublicKey;
use crate::keys::Identity;
use crate::relay::RelayClient;
use crate::relay_tls::RelayTlsSession;
use crate::rendezvous::ConnectRequest;

/// Take one served-session slot, if any is free.
///
/// One rule for both paths: the direct accept loop and the relay poller admit a served session through
/// here. Without the poller's use, the broker inbox was a way around `max_served`: one handler task per
/// drained request, unbounded by the cap that the direct path enforces.
pub(super) fn take_session_slot(slots: &Arc<Semaphore>) -> Option<tokio::sync::OwnedSemaphorePermit> {
    slots.clone().try_acquire_owned().ok()
}

/// Log a refused served session at most O(log n) times.
///
/// The accept loop runs at the dialer's rate; one synchronous `eprintln!` per refusal would let a caller
/// fill stderr (and the journal) without limit while the cap is full.
pub(super) fn refuse_logged(cap: usize) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static REFUSED: AtomicU64 = AtomicU64::new(0);
    let count = REFUSED.fetch_add(1, Ordering::Relaxed) + 1;
    if count == 1 || count.is_power_of_two() {
        eprintln!(
            "[summrise-mesh] serve at its {cap}-session cap; refused {count} connection(s) so far"
        );
    }
}

/// Aborts a spawned task when dropped.
///
/// A `serve` future can be aborted by its caller, and dropping it must stop the
/// relay poller that it started: the poller holds the handler and would
/// otherwise keep asking the broker for work for the life of the runtime.
pub(super) struct AbortOnDrop(JoinHandle<()>);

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
pub(super) fn servable_requester(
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
pub(super) async fn meet_at_relay(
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

/// Split a relay session id into its base and the relay it names.
///
/// A suffix that is not a socket address is treated as no suffix: the legacy id
/// was hex only, so this can only come from a malformed or foreign writer, and
/// the primary is then the safe meeting point.
pub(super) fn split_relay_session(session_id: &str) -> (&str, Option<SocketAddr>) {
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
pub(super) fn target_relay(relays: &[SocketAddr], session_id: &str) -> Option<SocketAddr> {
    match split_relay_session(session_id).1 {
        Some(relay) if relays.contains(&relay) => Some(relay),
        Some(_) => None,
        None => relays.first().copied(),
    }
}
