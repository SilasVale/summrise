//! The relay server: pair two clients by session id and splice their sockets.
//!
//! [`RelayServer`] owns the listener, the pairing table and the pairing cap.
//! One accepted connection runs [`handle_client`]: it claims a waiting slot or
//! pairs with the first client, and a completed pair is acknowledged and then
//! spliced frame body by frame body, opaque to the relay.
//!
//! Visibility note (a pure move from `relay.rs`): [`RelayServer`],
//! [`MAX_CONCURRENT_PAIRS`] and [`HANDSHAKE_TIMEOUT`] are re-exported by the
//! parent module, so their public paths are unchanged. The waiting-table sweep
//! and pairing-cap tests move with the state they test.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::{TcpListener, TcpStream, ToSocketAddrs};
use tokio::sync::{oneshot, Mutex, Semaphore};

use super::{
    copy_frames, read_control, validate_session_id, write_reply, PairRequest, RelayError,
    REASON_BAD_SESSION, REASON_BUSY, REASON_TIMEOUT,
};

/// The most pairings one relay serves at once, by default.
///
/// A pairing is two sockets, two tasks and the buffers a splice needs; 256 of them is far more than a
/// phase-2 deployment, while the cap keeps a public listener from being a descriptor and memory sink.
/// The refusal is a close, not a protocol message: the relay is the floor of the path, and a client
/// that cannot be paired retries or falls back exactly as it does on a timeout.
pub const MAX_CONCURRENT_PAIRS: usize = 256;

/// How long a freshly accepted socket may take to send its first pairing message.
///
/// The pairing permit is taken when the socket is accepted, so this bound is what keeps a host that
/// opens connections and says nothing from holding every permit for the whole pairing timeout.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// One relay process: a listener and the sessions it is pairing.
pub struct RelayServer {
    listener: TcpListener,
    pair_timeout: Duration,
    local: SocketAddr,
    state: Arc<Mutex<RelayState>>,
    /// One permit per live pairing; a connection that cannot take one is closed.
    pairs: Arc<Semaphore>,
    /// The cap `pairs` was built with, for the refusal's log line.
    capacity: usize,
}

/// The waiting and live sessions, guarded as one table so a pairing is
/// claimed atomically.
#[derive(Default)]
struct RelayState {
    waiting: HashMap<String, Waiting>,
    active: HashSet<String>,
}

/// A first client's slot, and the channel a second client uses to hand its
/// socket to that first task.
struct Waiting {
    reply: oneshot::Sender<TcpStream>,
    token: u64,
    /// When the slot was taken. The sweep uses it to drop slots whose waiter
    /// task is gone without having removed itself.
    created_at: Instant,
}

impl RelayState {
    /// Drop waiting slots older than the pair timeout.
    ///
    /// A slot is normally released by its pairing, its timeout, or the
    /// waiter's disconnect; this is the belt for the case where none of those
    /// ran (for example a task dropped at the wrong instant). Dropping the
    /// `Waiting` drops its sender, so a task still holding the receiver wakes
    /// with an error instead of waiting forever.
    fn sweep_waiting(&mut self, pair_timeout: Duration) {
        self.waiting
            .retain(|_, waiting| waiting.created_at.elapsed() <= pair_timeout);
    }
}

/// A token that lets a timed-out first client tell "my slot is still mine"
/// from "a second client claimed it while I was timing out".
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

/// What this client's pairing request turned into.
enum Claim {
    /// No one was waiting; this client waits for a second.
    Wait {
        reply: oneshot::Receiver<TcpStream>,
        token: u64,
    },
    /// A first client was waiting; this client's socket travels to it.
    Pair { waiting: Waiting },
    /// Another pair owns the session.
    Busy,
}

impl RelayServer {
    /// Bind a relay and set its pair timeout.
    ///
    /// The timeout bounds both the wait for a second client and the wait for
    /// the first client's pairing message: an accepted socket that says
    /// nothing cannot hold a task forever.
    pub async fn bind(
        address: impl ToSocketAddrs,
        pair_timeout: Duration,
    ) -> Result<Self, RelayError> {
        Self::with_capacity(address, pair_timeout, MAX_CONCURRENT_PAIRS).await
    }

    /// Bind a relay with an explicit concurrent-pairing cap.
    ///
    /// The cap is a deployment knob and a test seam: a test does not need 256 live sockets to observe
    /// the refusal.
    pub async fn with_capacity(
        address: impl ToSocketAddrs,
        pair_timeout: Duration,
        capacity: usize,
    ) -> Result<Self, RelayError> {
        let listener = TcpListener::bind(address).await?;
        let local = listener.local_addr()?;
        Ok(Self {
            listener,
            pair_timeout,
            local,
            state: Arc::new(Mutex::new(RelayState::default())),
            pairs: Arc::new(Semaphore::new(capacity)),
            capacity,
        })
    }

    /// The address the relay is bound to.
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// Accept and serve pairings until the process ends.
    ///
    /// Each client gets its own task; one slow client cannot stop another
    /// from pairing. Accept errors are transient (a full descriptor table
    /// clears), so the loop continues rather than taking the relay down.
    ///
    /// **A CONNECTION OVER [`MAX_CONCURRENT_PAIRS`] IS CLOSED, not queued**: the permit is taken before
    /// the socket is read, so a public listener cannot be held open by dialers waiting for pairings that
    /// have no slot. A refused client sees EOF and takes the same fallback a timeout sends it to.
    pub async fn run(&self) {
        loop {
            let (stream, from) = match self.listener.accept().await {
                Ok(pair) => pair,
                Err(error) => {
                    // A LISTENER THAT KEEPS FAILING IS NOT A REASON TO SPIN: accept errors that
                    // persist (EMFILE, a firewall change) would otherwise make this the busiest
                    // thread on the host while serving nobody.
                    eprintln!("[summrise-relay] accept failed: {error}; backing off 100 ms");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            // THE PERMIT IS TAKEN BEFORE THE SOCKET IS READ, so a connection that cannot be served is
            // closed instead of holding a task and a socket while it waits for a pairing that will not
            // start. `try_acquire_owned` (not `acquire`) is the point: the accept loop must not block.
            let permit = match self.pairs.clone().try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) => {
                    // THIS CRATE HAS NO LOGGER; the relay binary is the only writer, and a refusal an
                    // operator can see costs one line rather than a dependency.
                    eprintln!(
                        "[summrise-relay] at its {}-pairing cap; closing the connection from {from}",
                        self.capacity
                    );
                    drop(stream);
                    continue;
                }
            };
            let state = self.state.clone();
            let pair_timeout = self.pair_timeout;
            tokio::spawn(async move {
                let _ = handle_client(stream, state, pair_timeout).await;
                drop(permit);
            });
        }
    }
}

/// Read one client's request, pair it, and (for the first client) splice.
async fn handle_client(
    mut stream: TcpStream,
    state: Arc<Mutex<RelayState>>,
    pair_timeout: Duration,
) -> Result<(), RelayError> {
    let _ = stream.set_nodelay(true);
    let request: PairRequest =
        match tokio::time::timeout(pair_timeout, read_control(&mut stream)).await {
            Ok(result) => result?,
            Err(_) => {
                write_reply(&mut stream, false, Some(REASON_TIMEOUT)).await?;
                return Ok(());
            }
        };
    if validate_session_id(&request.session).is_err() {
        write_reply(&mut stream, false, Some(REASON_BAD_SESSION)).await?;
        return Ok(());
    }
    let session = request.session;

    let (sender, receiver) = oneshot::channel();
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    let claim = {
        let mut table = state.lock().await;
        // A waiting slot whose task is gone must not pair a later dialer with
        // a socket nobody owns. The waiter's own task also removes it on
        // disconnect; this sweep covers a slot that outlived its owner.
        table.sweep_waiting(pair_timeout);
        if table.active.contains(&session) {
            Claim::Busy
        } else if let Some(waiting) = table.waiting.remove(&session) {
            table.active.insert(session.clone());
            Claim::Pair { waiting }
        } else {
            table.waiting.insert(
                session.clone(),
                Waiting {
                    reply: sender,
                    token,
                    created_at: Instant::now(),
                },
            );
            Claim::Wait {
                reply: receiver,
                token,
            }
        }
    };

    match claim {
        Claim::Busy => {
            write_reply(&mut stream, false, Some(REASON_BUSY)).await?;
            Ok(())
        }
        Claim::Pair { waiting } => {
            if waiting.reply.is_closed() {
                // The first client timed out and dropped its receiver between
                // our claim and our send. Undo the claim so the session is not
                // left permanently busy.
                state.lock().await.active.remove(&session);
                write_reply(&mut stream, false, Some(REASON_TIMEOUT)).await?;
                return Ok(());
            }
            match waiting.reply.send(stream) {
                // The first task owns both ends now and answers both clients.
                Ok(()) => Ok(()),
                Err(mut stream) => {
                    state.lock().await.active.remove(&session);
                    write_reply(&mut stream, false, Some(REASON_BUSY)).await?;
                    Ok(())
                }
            }
        }
        Claim::Wait { mut reply, token } => {
            // The wait ends three ways: a partner claims the slot, the pair
            // timeout fires, or the waiting client goes away. The third is
            // the one the socket cannot tell us by itself, so watch both the
            // pairing channel and the client's read side. `peek` never
            // consumes a byte; a waiter that sends data before the ack is a
            // client that does not speak the protocol, and its slot is
            // released too.
            enum Waited {
                Paired(Result<TcpStream, oneshot::error::RecvError>),
                Gone,
            }
            let wait = async {
                let mut probe = [0u8; 1];
                tokio::select! {
                    paired = &mut reply => Waited::Paired(paired),
                    _closed = stream.peek(&mut probe) => Waited::Gone,
                }
            };
            match tokio::time::timeout(pair_timeout, wait).await {
                Ok(Waited::Paired(Ok(partner))) => {
                    pair_and_splice(stream, partner, state, session).await
                }
                Ok(Waited::Paired(Err(_))) => {
                    // The sender disappeared; nobody paired with us.
                    write_reply(&mut stream, false, Some(REASON_TIMEOUT)).await?;
                    Ok(())
                }
                Ok(Waited::Gone) => {
                    // Remove the slot if it is still this task's. If a partner
                    // claimed it at the same instant, take its socket so the
                    // session is not left active with no splice, then release
                    // the session: the waiter's own stream is gone, so there
                    // is nothing to splice.
                    let still_ours = remove_if_ours(&state, &session, token).await;
                    if still_ours {
                        let _ = write_reply(&mut stream, false, Some(REASON_TIMEOUT)).await;
                    } else {
                        let _ = reply.await;
                        state.lock().await.active.remove(&session);
                    }
                    Ok(())
                }
                Err(_) => {
                    // The timer fired, but a second client may have claimed the
                    // slot at the same instant. Remove the slot only if it is
                    // still this task's; if it is gone, the partner's socket is
                    // on its way and pairing wins over the timeout.
                    let still_ours = remove_if_ours(&state, &session, token).await;
                    if still_ours {
                        write_reply(&mut stream, false, Some(REASON_TIMEOUT)).await?;
                        return Ok(());
                    }
                    let partner = reply.await.map_err(|_| {
                        RelayError::Refused(
                            "the pairing handshake was dropped before it arrived".to_owned(),
                        )
                    })?;
                    pair_and_splice(stream, partner, state, session).await
                }
            }
        }
    }
}

/// Remove `session`'s waiting slot only if it still belongs to `token`.
///
/// The token distinguishes "my slot" from "a partner claimed it and my task
/// lost the race", which is the difference between answering a timeout and
/// splicing to a live partner.
async fn remove_if_ours(state: &Arc<Mutex<RelayState>>, session: &str, token: u64) -> bool {
    let mut table = state.lock().await;
    let ours = table
        .waiting
        .get(session)
        .is_some_and(|waiting| waiting.token == token);
    if ours {
        table.waiting.remove(session);
    }
    ours
}

/// Acknowledge both clients, splice until one side closes, then release the
/// session id.
async fn pair_and_splice(
    mut first: TcpStream,
    second: TcpStream,
    state: Arc<Mutex<RelayState>>,
    session: String,
) -> Result<(), RelayError> {
    let result = async {
        write_reply(&mut first, true, None).await?;
        let mut second = second;
        write_reply(&mut second, true, None).await?;
        splice(first, second).await
    }
    .await;
    // A session id is reusable once its splice ends; holding it forever would
    // turn a transient pairing into a permanent refusal.
    state.lock().await.active.remove(&session);
    result
}

/// Copy frame bodies in both directions until either direction ends.
///
/// Whichever direction finishes first cancels the other; dropping both
/// write halves closes the peer's read side, so the survivor observes
/// [`FrameError::Closed`] rather than hanging.
async fn splice(first: TcpStream, second: TcpStream) -> Result<(), RelayError> {
    let (mut first_reader, mut first_writer) = first.into_split();
    let (mut second_reader, mut second_writer) = second.into_split();
    let first_to_second = copy_frames(&mut first_reader, &mut second_writer);
    let second_to_first = copy_frames(&mut second_reader, &mut first_writer);
    tokio::select! {
        result = first_to_second => result.map_err(RelayError::from),
        result = second_to_first => result.map_err(RelayError::from),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::write_control;
    use tokio::io::AsyncReadExt;

    /// **THE CAP IS TAKEN AT ACCEPT, NOT AT THE HELLO.** One client asking for a session holds a permit
    /// while it waits for a partner; a second connection is accepted and CLOSED rather than queued, so a
    /// public relay cannot be buried in sockets and tasks that are waiting for pairings.
    #[tokio::test]
    async fn a_relay_at_its_pairing_cap_closes_a_new_connection() {
        let relay = Arc::new(
            RelayServer::with_capacity("127.0.0.1:0", Duration::from_secs(5), 1)
                .await
                .expect("a relay"),
        );
        let address = relay.local_addr();
        let server = Arc::clone(&relay);
        let task = tokio::spawn(async move { server.run().await });

        // The first client asks for a session and waits: its task holds the only permit.
        let mut first = TcpStream::connect(address)
            .await
            .expect("a connection to the relay");
        write_control(
            &mut first,
            &PairRequest {
                session: "held".to_owned(),
            },
        )
        .await
        .expect("the pairing request");
        for _ in 0..100 {
            if relay.state.lock().await.waiting.contains_key("held") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            relay.state.lock().await.waiting.contains_key("held"),
            "the first client must be waiting before the cap is tested"
        );

        // The second is closed without a reply: a permit is not a queue position.
        let mut second = TcpStream::connect(address)
            .await
            .expect("a connection to the relay");
        let mut byte = [0u8; 1];
        let read = tokio::time::timeout(Duration::from_secs(1), second.read(&mut byte))
            .await
            .expect("the refusal is prompt")
            .expect("a read, not a reset mid-frame");
        assert_eq!(read, 0, "a connection the relay cannot pair is closed");

        drop(first);
        task.abort();
    }

    #[test]
    fn the_waiting_table_sweeps_slots_older_than_the_pair_timeout() {
        let mut state = RelayState::default();
        let (old_sender, _old_receiver) = oneshot::channel();
        state.waiting.insert(
            "old".to_owned(),
            Waiting {
                reply: old_sender,
                token: 1,
                created_at: Instant::now() - Duration::from_secs(2),
            },
        );
        let (current_sender, _current_receiver) = oneshot::channel();
        state.waiting.insert(
            "current".to_owned(),
            Waiting {
                reply: current_sender,
                token: 2,
                created_at: Instant::now(),
            },
        );

        state.sweep_waiting(Duration::from_secs(1));

        assert!(
            !state.waiting.contains_key("old"),
            "an expired waiting slot must be removed"
        );
        assert!(
            state.waiting.contains_key("current"),
            "a current waiter must survive the sweep"
        );
    }
}
