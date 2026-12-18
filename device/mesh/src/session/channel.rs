//! A live channel to one peer, and the halves that carry it.
//!
//! [`Channel`] is one authenticated connection - direct QUIC or relayed TLS -
//! and the frames that cross it. [`ServeHalf`] is the accept loop detached from
//! the session so a device can serve and dial from one identity, and
//! [`DialHandle`] is the shared, mutex-guarded dialer for the other direction.

use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;

use super::brokers::{poll_requests, BrokerSet, NoteDedupe};
use super::config::{MAX_SERVED_SESSIONS, REQUEST_POLL_INTERVAL};
use super::{
    meet_at_relay, refuse_logged, servable_requester, split_relay_session, take_session_slot,
    target_relay, AbortOnDrop, MeshSession, PeerFilter, PeerId, SessionError,
};
use crate::endpoint::{EndpointError, MeshEndpoint, PeerSession};
use crate::frame::{self, Frame};
use crate::hello::{PinResolver, PublicKey};
use crate::keys::{self, Identity};
use crate::relay_tls::{RelayRecvHalf, RelaySendHalf, RelayTlsSession};
use crate::rendezvous::{self, Rendezvous};

/// The serve half of a session, detached from it.
///
/// [`MeshSession::serve`] borrows the whole session for as long as it runs, and
/// [`MeshSession::connect`] needs the session mutably. A device that must accept peers and dial
/// a target from one identity therefore cannot do both with one session - and a second session
/// with the same key is not a workaround: broker registration and the one-shot request inbox
/// are per peer id, so the two sessions would steal each other's connect notes. This half owns
/// what serving needs, so the session itself stays free for `connect`.
#[derive(Clone)]
pub struct ServeHalf {
    pub(super) endpoint: MeshEndpoint,
    pub(super) registration: Rendezvous,
    pub(super) brokers: Arc<BrokerSet>,
    pub(super) relays: Vec<SocketAddr>,
    pub(super) identity: Identity,
}

impl ServeHalf {
    /// The relay the single-relay paths meet at, when one is configured.
    fn relay_addr(&self) -> Option<SocketAddr> {
        self.relays.first().copied()
    }

    /// Serve incoming connections until the endpoint closes.
    pub async fn serve<H, Fut>(
        &self,
        handshake_timeout: Duration,
        handler: H,
    ) -> Result<(), SessionError>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.serve_with_cap(handshake_timeout, handler, MAX_SERVED_SESSIONS)
            .await
    }

    /// The same accept loop with an explicit concurrent-session cap.
    pub async fn serve_with_cap<H, Fut>(
        &self,
        handshake_timeout: Duration,
        handler: H,
        max_served: usize,
    ) -> Result<(), SessionError>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.serve_with_cap_and_filter(handshake_timeout, Arc::new(|_| true), handler, max_served)
            .await
    }

    /// [`serve_with_cap`](Self::serve_with_cap) with the peer filter of [`MeshSession::serve_with_filter`].
    pub async fn serve_with_cap_and_filter<H, Fut>(
        &self,
        handshake_timeout: Duration,
        filter: PeerFilter,
        handler: H,
        max_served: usize,
    ) -> Result<(), SessionError>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let handler = Arc::new(handler);
        // ONE PERMIT PER SERVED SESSION. The permit is taken BEFORE the handshake (a dialer that has
        // completed a handshake but says nothing still costs a connection and a task) and is carried
        // into the connection's task, so it is released exactly when that task ends.
        let slots = Arc::new(Semaphore::new(max_served));
        // The relay inbox is drained in its own task: a broker poll must not
        // hold the direct accept loop. The guard aborts the poller when this
        // future ends or is dropped, so an aborted `serve` does not leave a
        // task polling the broker forever.
        let _relay_poller =
            self.spawn_relay_poller(Arc::clone(&handler), Arc::clone(&slots), filter);
        loop {
            let incoming = match self.endpoint.accept_incoming().await {
                Ok(incoming) => incoming,
                // The endpoint is closed: dropped, or closed by its owner.
                Err(EndpointError::Closed) => return Ok(()),
                Err(error) => return Err(SessionError::Endpoint(error)),
            };
            let Some(permit) = take_session_slot(&slots) else {
                // Dropping the un-accepted `Incoming` refuses the connection without a handshake; the
                // dialer sees a failed connect, not a session that waits for a slot.
                drop(incoming);
                refuse_logged(max_served);
                continue;
            };
            let endpoint = self.endpoint.clone();
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let session = match endpoint
                    .accept_authenticated_within(incoming, &PeerKeyResolver, handshake_timeout)
                    .await
                {
                    Ok(session) => session,
                    // A stalled connection, an unknown key and a bad hello
                    // are all closed by the endpoint. One refusal is not the
                    // end of the accept loop.
                    Err(_) => return,
                };
                let peer = session.peer();
                let peer_id = keys::hex_encode(&peer);
                let channel = Channel {
                    peer,
                    peer_id: peer_id.clone(),
                    transport: Transport::Direct(session),
                };
                handler(peer_id, channel).await;
                drop(permit);
            });
        }
    }

    /// Start the relay inbox poller for [`ServeHalf::serve`].
    ///
    /// The task owns a copy of the rendezvous client, the identity and the
    /// handler, so it does not borrow the session. `None` when the session has
    /// no relay: a request would have nowhere to meet. The returned guard
    /// aborts the task when it is dropped.
    fn spawn_relay_poller<H, Fut>(
        &self,
        handler: Arc<H>,
        slots: Arc<Semaphore>,
        filter: PeerFilter,
    ) -> Option<AbortOnDrop>
    where
        H: Fn(String, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        // A relay gates the poller; the exact relay for each request comes from
        // its signed session id, because a target refuses one it does not
        // configure.
        self.relay_addr()?;
        let relays = self.relays.clone();
        let registration = self.registration.clone();
        let brokers = Arc::clone(&self.brokers);
        let identity = self.identity.clone();
        let my_id = identity.public_hex();
        let my_key = identity.public_bytes();
        let task = tokio::spawn(async move {
            let mut ticks = tokio::time::interval(REQUEST_POLL_INTERVAL);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut dedupe = NoteDedupe::new();
            loop {
                ticks.tick().await;
                // A broker that is unreachable, or that has forgotten this
                // session, is retried on the next tick: an idle device must
                // keep accepting direct connections even when the inbox
                // cannot be read.
                for request in poll_requests(&registration, &brokers, &my_id).await {
                    // The same note waits at every broker the dialer reached;
                    // meeting it twice would open two relays for one pair.
                    if !dedupe.admit(&request, rendezvous::now_ms()) {
                        continue;
                    }
                    let Some(requester) = servable_requester(&request, &my_id, &my_key) else {
                        // A request for another target, one that no longer
                        // verifies, or our own key: refuse it, keep polling.
                        continue;
                    };
                    // The caller's predicate, before the note costs a serve slot: a revoked
                    // requester is dropped like any other refused note.
                    if !filter(&request.requester_id) {
                        continue;
                    }
                    let Some(relay) = target_relay(&relays, &request.session_id) else {
                        if let (_, Some(named)) = split_relay_session(&request.session_id) {
                            eprintln!(
                                "[summrise-mesh] dropping a relay request naming {named}: not in this session's relay set"
                            );
                        }
                        continue;
                    };
                    // THE INBOX IS NOT A WAY AROUND THE CAP: a relayed session takes the same permit
                    // as a direct one. With no slot the request is dropped; it is one-shot at the
                    // broker, and the dialer's relay patience produces its own typed timeout.
                    let Some(permit) = take_session_slot(&slots) else {
                        continue;
                    };
                    let handler = Arc::clone(&handler);
                    let identity = identity.clone();
                    tokio::spawn(async move {
                        if let Some(channel) =
                            meet_at_relay(&identity, relay, requester, request).await
                        {
                            let peer_id = channel.peer_id().to_owned();
                            handler(peer_id, channel).await;
                        }
                        drop(permit);
                    });
                }
            }
        });
        Some(AbortOnDrop(task))
    }
}

/// A cloneable handle that dials over a session whose serve half runs elsewhere.
///
/// [`MeshSession::connect`] takes `&mut MeshSession`, so a shared session cannot be dialed
/// through `&self` directly. The handle holds the session behind a mutex: callers clone the
/// handle, and one dial runs at a time - the session's own rule that one path belongs to one
/// peer at a time.
#[derive(Clone)]
pub struct DialHandle {
    session: Arc<tokio::sync::Mutex<MeshSession>>,
}

impl DialHandle {
    /// Wrap a session for shared dialing. Take its [`ServeHalf`] first if it must also serve.
    pub fn new(session: MeshSession) -> Self {
        Self {
            session: Arc::new(tokio::sync::Mutex::new(session)),
        }
    }

    /// Reach `peer` and return a channel, exactly as [`MeshSession::connect`] does.
    pub async fn dial(&self, peer: &PeerId, now_ms: u64) -> Result<Channel, SessionError> {
        self.session.lock().await.connect(peer, now_ms).await
    }

    /// Reach `peer`'s serve half and return a channel, as
    /// [`MeshSession::connect_as_client`] does: the call always dials, so a
    /// concurrent call from the peer cannot be taken by a key-ordered accept in
    /// this process and crossed with this channel.
    pub async fn connect_as_client(
        &self,
        peer: &PeerId,
        now_ms: u64,
    ) -> Result<Channel, SessionError> {
        self.session
            .lock()
            .await
            .connect_as_client(peer, now_ms)
            .await
    }

    /// Reach `peer`'s serve half seeded with already-known UDP candidates: the first rendezvous
    /// uses them instead of a broker lookup, exactly as
    /// [`MeshSession::connect_as_client_with_candidates`] documents. A retry that needs fresh
    /// candidates still falls back to the broker lookup.
    pub async fn connect_as_client_with_candidates(
        &self,
        peer: &PeerId,
        now_ms: u64,
        seeded_candidates: Vec<SocketAddr>,
    ) -> Result<Channel, SessionError> {
        self.session
            .lock()
            .await
            .connect_as_client_with_candidates(peer, now_ms, seeded_candidates)
            .await
    }
}

/// The session's pin resolver: a mesh peer id **is** its public key.
///
/// There is no separate directory for a passive session: a hello that names a
/// key is verified against that same key. A peer id that is not an Ed25519
/// public key in hex resolves to nothing and is refused.
struct PeerKeyResolver;

impl PinResolver for PeerKeyResolver {
    fn resolve(&self, peer_id: &str) -> Option<PublicKey> {
        Identity::public_from_hex(peer_id).ok()
    }
}

/// A live frame channel to one peer, direct or relayed.
pub struct Channel {
    pub(super) peer: PublicKey,
    pub(super) peer_id: String,
    pub(super) transport: Transport,
}

pub(super) enum Transport {
    Direct(PeerSession),
    Relayed(RelayTlsSession),
}

impl fmt::Debug for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Channel")
            .field("peer", &keys::hex_encode(&self.peer))
            .field(
                "transport",
                &match &self.transport {
                    Transport::Direct(_) => "direct",
                    Transport::Relayed(_) => "relayed",
                },
            )
            .finish_non_exhaustive()
    }
}

impl Channel {
    /// The peer's pinned public key.
    pub fn peer(&self) -> PublicKey {
        self.peer
    }

    /// The peer's rendezvous name: its public key in hex.
    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }

    /// Whether this channel runs peer to peer (not through the relay).
    pub fn is_direct(&self) -> bool {
        matches!(&self.transport, Transport::Direct(_))
    }

    /// Send one frame.
    pub async fn send_frame(&mut self, frame: &Frame) -> Result<(), SessionError> {
        match &mut self.transport {
            Transport::Direct(session) => frame::write(session.send(), frame)
                .await
                .map_err(SessionError::from),
            Transport::Relayed(session) => {
                session.send_frame(frame).await.map_err(SessionError::from)
            }
        }
    }

    /// Read one frame.
    pub async fn recv_frame(&mut self) -> Result<Frame, SessionError> {
        match &mut self.transport {
            Transport::Direct(session) => frame::read(session.recv())
                .await
                .map_err(SessionError::from),
            Transport::Relayed(session) => session.recv_frame().await.map_err(SessionError::from),
        }
    }

    /// Split this channel into independent send and receive halves (C5a-S3).
    ///
    /// A [`Channel`] moves both directions through `&mut self`, so one task cannot
    /// read frames while another writes them — exactly what a bidirectional stream
    /// needs (downstream chunks read concurrently with upstream frames written).
    /// Splitting is a true split, not a lock held across a read:
    ///
    /// - Direct: the QUIC session already owns separate send/recv streams
    ///   ([`PeerSession::into_parts`]); each half also keeps a clone of the
    ///   connection handle so neither half's drop can tear the connection down
    ///   from under the other.
    /// - Relayed: [`RelayTlsSession::into_split`] shares the one TLS stream via
    ///   `tokio::io::split`, whose lock is held only inside a poll, never across
    ///   either caller's `.await`.
    ///
    /// Dropping either half half-closes only its own direction; the sibling keeps
    /// working until it is dropped too.
    pub fn split(self) -> (ChannelSendHalf, ChannelRecvHalf) {
        let peer_id = self.peer_id.clone();
        match self.transport {
            Transport::Direct(session) => {
                let (connection, _peer, _hello, send, recv) = session.into_parts();
                (
                    ChannelSendHalf {
                        peer_id: peer_id.clone(),
                        transport: SendTransport::Direct {
                            connection: connection.clone(),
                            send,
                        },
                    },
                    ChannelRecvHalf {
                        peer_id,
                        transport: RecvTransport::Direct { connection, recv },
                    },
                )
            }
            Transport::Relayed(session) => {
                let (send, recv) = session.into_split();
                (
                    ChannelSendHalf {
                        peer_id: peer_id.clone(),
                        transport: SendTransport::Relayed(send),
                    },
                    ChannelRecvHalf {
                        peer_id,
                        transport: RecvTransport::Relayed(recv),
                    },
                )
            }
        }
    }
}

enum SendTransport {
    Direct {
        // Kept alive so dropping the send stream can never close the connection
        // the receive half still reads from.
        #[allow(dead_code)]
        connection: quinn::Connection,
        send: quinn::SendStream,
    },
    Relayed(RelaySendHalf),
}

enum RecvTransport {
    Direct {
        #[allow(dead_code)]
        connection: quinn::Connection,
        recv: quinn::RecvStream,
    },
    Relayed(RelayRecvHalf),
}

/// The write half of a split [`Channel`]: send frames concurrently with the
/// [`ChannelRecvHalf`] sibling's reads.
pub struct ChannelSendHalf {
    peer_id: String,
    transport: SendTransport,
}

impl ChannelSendHalf {
    /// The peer's rendezvous name: its public key in hex.
    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }

    /// Whether this half runs peer to peer (not through the relay).
    pub fn is_direct(&self) -> bool {
        matches!(self.transport, SendTransport::Direct { .. })
    }

    /// Send one frame.
    pub async fn send_frame(&mut self, frame: &Frame) -> Result<(), SessionError> {
        match &mut self.transport {
            SendTransport::Direct { send, .. } => {
                frame::write(send, frame).await.map_err(SessionError::from)
            }
            SendTransport::Relayed(session) => {
                session.send_frame(frame).await.map_err(SessionError::from)
            }
        }
    }
}

/// The read half of a split [`Channel`].
pub struct ChannelRecvHalf {
    peer_id: String,
    transport: RecvTransport,
}

impl ChannelRecvHalf {
    /// The peer's rendezvous name: its public key in hex.
    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }

    /// Whether this half runs peer to peer (not through the relay).
    pub fn is_direct(&self) -> bool {
        matches!(self.transport, RecvTransport::Direct { .. })
    }

    /// Read one frame.
    pub async fn recv_frame(&mut self) -> Result<Frame, SessionError> {
        match &mut self.transport {
            RecvTransport::Direct { recv, .. } => {
                frame::read(recv).await.map_err(SessionError::from)
            }
            RecvTransport::Relayed(session) => {
                session.recv_frame().await.map_err(SessionError::from)
            }
        }
    }
}

impl fmt::Debug for ChannelSendHalf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelSendHalf")
            .field("peer_id", &self.peer_id)
            .field("direct", &self.is_direct())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ChannelRecvHalf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelRecvHalf")
            .field("peer_id", &self.peer_id)
            .field("direct", &self.is_direct())
            .finish_non_exhaustive()
    }
}
