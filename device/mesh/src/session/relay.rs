//! The relay path of a connect: choosing a relay, meeting there, and leaving the note.
//!
//! A connect that cannot punch through falls to the relay floor. The relay set is
//! probed in cursor order ([`choose_relay`]), a dead one rotates the cursor, and
//! the pair meets at the session id the signed connect note names. The note is
//! left at every reachable broker ([`MeshSession::leave_request_everywhere`]) so
//! a serving peer that is not in `connect` can still learn where to meet.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::task::JoinSet;

use crate::keys;
use crate::relay::RelayClient;
use crate::relay_tls::RelayTlsSession;
use crate::rendezvous::{self, ConnectRequest, RendezvousError};

use crate::hello::PublicKey;

use super::channel::Transport;
use super::{Channel, MeshSession, SessionError, RELAY_PATIENCE, REQUEST_TTL_MS};

impl MeshSession {
    /// The relay the single-relay paths meet at, when one is configured.
    fn relay_addr(&self) -> Option<SocketAddr> {
        self.relays.first().copied()
    }

    /// The relay the next connect attempt starts from.
    pub(super) fn relay_cursor(&self) -> usize {
        self.relay_cursor.load(Ordering::Relaxed)
    }

    /// Leave a relay that failed to pair: the next connect starts after it.
    fn advance_relay_cursor(&self) {
        self.relay_cursor.fetch_add(1, Ordering::Relaxed);
    }

    /// Probe the relay set from the cursor and return the relay to use.
    pub(super) async fn choose_relay(&self) -> Option<SocketAddr> {
        choose_relay(&self.relays, self.relay_cursor()).await
    }

    /// Pair through the relay and run TLS inside the splice.
    ///
    /// The relay is the floor: there is no fallback below it. Before dialling,
    /// this leaves a signed connect request at the broker naming the pair's
    /// relay session, so a serving peer that is not in `connect` can learn
    /// where to meet. The request's ttl is this side's patience for that
    /// meeting: if it passes with no serving peer, the result is
    /// [`SessionError::RequestExpired`], not a wait on the relay's own, longer
    /// pair timeout. The TLS roles are computed by
    /// [`RelayTlsSession::for_peer`] from the two keys, the same rule the
    /// direct attempt uses.
    pub(super) async fn relay_channel(
        &self,
        peer_key: &PublicKey,
        peer_id: &str,
    ) -> Result<Channel, SessionError> {
        // The operator's rollback: one relay and the legacy random id.
        let relay_set = relay_set_enabled_from(std::env::var(RELAY_SET_ENV).ok().as_deref());
        let relay = if relay_set {
            self.choose_relay().await
        } else {
            self.relay_addr()
        }
        .ok_or(SessionError::RelayUnavailable)?;
        // THE SESSION ID IS RANDOM, not the two public keys concatenated. A derivable id let anyone
        // who can reach the relay open two connections under a pair's id and sit on the splice,
        // denying that pair the floor for as long as they cared to try. The id travels in the signed
        // request below, so the serving peer still learns it — from the requester, not from the keys.
        // In the set form the id also names the relay this pair meets on: the suffix is inside the
        // signed request, so a target can refuse a relay it does not configure.
        let session_id = if relay_set {
            relay_session_id(relay)
        } else {
            random_session_id()
        };

        // Publish the meeting before joining the relay: the serving peer
        // learns the session id only from this request, so the note must exist
        // before the dialer starts waiting for a counterpart. The same signed
        // note goes to every broker that answers, so a serving peer polling any
        // surviving broker can learn it.
        let request = self.leave_request_everywhere(peer_id, &session_id).await?;
        let patience = Duration::from_millis(request.ttl_ms).min(RELAY_PATIENCE);

        let stream =
            match tokio::time::timeout(patience, RelayClient::connect(relay, &session_id)).await {
                Ok(Ok(client)) => client.into_inner(),
                Ok(Err(error)) => {
                    // The relay never paired; the next connect starts at the next one.
                    if relay_set {
                        self.advance_relay_cursor();
                    }
                    return Err(SessionError::from(error));
                }
                Err(_) => {
                    if relay_set {
                        self.advance_relay_cursor();
                    }
                    return Err(SessionError::RequestExpired);
                }
            };

        // The server side of `for_peer` resolves the client's hex key; both
        // sessions already know that key, so one entry is the whole directory.
        let resolver = HashMap::from([(peer_id.to_owned(), *peer_key)]);
        let session = tokio::time::timeout(
            RELAY_PATIENCE,
            RelayTlsSession::for_peer(&self.identity, peer_key, stream, &resolver),
        )
        .await
        .map_err(|_| SessionError::RelayTimeout)?
        .map_err(SessionError::from)?;

        Ok(Channel {
            peer: *peer_key,
            peer_id: peer_id.to_owned(),
            transport: Transport::Relayed(session),
        })
    }

    /// Leave the same signed connect note at every reachable broker.
    ///
    /// The note is signed once, so every broker verifies identical bytes. One
    /// accepted note is enough to continue to the relay; a broker that answers
    /// 404 is alive (it simply has never seen the target) and is recorded as
    /// such, while a broker that fails the exchange is recorded in the shared
    /// health and retried by the next connect. When no broker took the note,
    /// the last transport error is returned if there was one, and
    /// [`SessionError::UnknownPeer`] only when every broker answered 404.
    pub(super) async fn leave_request_everywhere(
        &self,
        peer_id: &str,
        session_id: &str,
    ) -> Result<ConnectRequest, SessionError> {
        let note = self
            .registration
            .signed_request(peer_id, session_id, REQUEST_TTL_MS)?;
        let mut tasks = JoinSet::new();
        for index in self.brokers.attempt_order(rendezvous::now_ms()) {
            let registration = self.registration.clone();
            let broker = self.brokers.origin(index);
            let note = note.clone();
            tasks.spawn(async move { (index, registration.leave_request(&broker, &note).await) });
        }
        let mut accepted = 0usize;
        let mut last_error: Option<RendezvousError> = None;
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((index, Ok(()))) => {
                    self.brokers.record_success(index);
                    accepted += 1;
                }
                Ok((index, Err(RendezvousError::UnknownPeer(_)))) => {
                    self.brokers.record_success(index);
                }
                Ok((index, Err(error))) => {
                    self.brokers.record_failure(index, rendezvous::now_ms());
                    last_error = Some(error);
                }
                Err(_) => {
                    last_error = Some(RendezvousError::Malformed(
                        "a broker request task failed".to_owned(),
                    ));
                }
            }
        }
        if accepted > 0 {
            return Ok(note);
        }
        match last_error {
            Some(error) => Err(SessionError::Rendezvous(error)),
            None => Err(SessionError::UnknownPeer(note.target_id.clone())),
        }
    }
}

/// The legacy relay session id: 16 random bytes in hex.
///
/// It is random, not derived from the two public keys: a derivable id would let
/// anyone who can reach the relay sit on a pair's splice. The id travels in the
/// signed connect request, so the serving peer learns it from the requester.
fn random_session_id() -> String {
    let mut bytes = [0u8; 16];
    rand::fill(&mut bytes);
    keys::hex_encode(&bytes)
}

/// The environment flag that restores the legacy single-relay path.
const RELAY_SET_ENV: &str = "SUMMRISE_C2_RELAY_SET";

/// Whether the relay set is enabled: on unless the operator sets `0`.
///
/// The rollback is one relay and the legacy random session id, exactly the path
/// before this slice; nothing is deleted and an old target is unaffected.
pub(super) fn relay_set_enabled_from(value: Option<&str>) -> bool {
    !matches!(value, Some("0"))
}

/// The relay session id for a set: the legacy random base plus the relay the
/// pair meets on.
///
/// The suffix travels inside the signed [`ConnectRequest`], so the requester's
/// key authenticates the relay choice. The relay treats the id as opaque bytes;
/// only the peers parse it. Worst case `[<45-char IPv6>]:65535` is 47 bytes, so
/// 32 + 1 + 47 = 80 is under the relay's 128-byte cap.
pub(super) fn relay_session_id(relay: SocketAddr) -> String {
    format!("{}@{relay}", random_session_id())
}

/// Probe the relays in cursor order and return the first reachable one.
///
/// A probe is a bounded TCP connect ([`RelayClient::probe`]), so a dead relay
/// costs at most its bound instead of a pairing timeout. When none answers, the
/// first in order is returned: the pairing then fails typed and rotates the
/// cursor, which is better than claiming no relay is configured.
pub(super) async fn choose_relay(relays: &[SocketAddr], start: usize) -> Option<SocketAddr> {
    let count = relays.len();
    if count == 0 {
        return None;
    }
    let start = start % count;
    for offset in 0..count {
        let relay = relays[(start + offset) % count];
        if RelayClient::probe(relay).await {
            return Some(relay);
        }
    }
    Some(relays[start])
}
