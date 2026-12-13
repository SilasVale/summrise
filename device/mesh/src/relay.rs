//! The relay floor: one TCP splice, two peers, opaque frames.
//!
//! **Why the floor exists.** A NAT that maps per destination, or a firewall
//! that drops unsolicited UDP, can make a direct path impossible. A public
//! relay both peers can dial is then the only path that works. The design
//! calls it the floor, not the default: a direct path is preferred whenever
//! the punch opens one.
//!
//! **Pairing is the whole public surface.** A [`RelayClient`] pairs two
//! streams and then gets out of the way: [`RelayClient::into_inner`] hands
//! back the raw `TcpStream`, which is the only public way to reach the splice
//! after [`RelayClient::connect`]. There is deliberately no public
//! frame-level `send`/`recv`: a frame handed to those would be plaintext the
//! relay can read. Frames move over a paired splice only inside
//! [`crate::relay_tls`], which runs pinned TLS through the stream and is the
//! session's only relay path. The crate-private frame methods exist for this
//! module's own tests.
//!
//! **The relay is a splicer, not a party.** Two clients call
//! [`RelayClient::connect`] with the same session id; the first waits, the
//! second pairs with it, and the relay copies **length-prefixed frame
//! bodies** in both directions. It reads the four-byte length, checks it
//! against [`crate::frame::MAX_FRAME_BYTES`] before allocating, and writes
//! the body unchanged. **It never calls `serde_json` on a data frame and
//! never looks at `payload`** — the only JSON it parses is the pairing
//! control message below, which names a session and carries no user data.
//! The payload is opaque bytes between the two peers, which is what lets
//! [`crate::relay_tls`] put TLS through the splice without teaching the relay
//! about it.
//!
//! **The protocol.**
//!
//! ```text
//! client ──TCP──> relay
//!   [u32 length][{"session":"..."}]      the pairing request
//!   [u32 length][{"ok":true}]            when a peer is there
//!   [u32 length][frame body] ...         opaque in both directions
//! ```
//!
//! The first client's request waits for a second. A session already in use
//! is refused immediately; a first client that waits past the pair timeout
//! is answered with `{"ok":false,"reason":"pair timeout"}`. When either side
//! of a live splice closes, the relay closes the other side, and that side's
//! [`frame::read`](crate::frame::read) reports [`FrameError::Closed`].
//!
//! **The pair timeout is an input.** It is the caller's value, not a
//! constant in this module, because the fallback decision belongs to
//! `summrise-core`'s `Path`.

use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use tokio::net::TcpListener;

#[cfg(test)]
use crate::frame::{self, Frame, FrameError};
use crate::frame::{LENGTH_PREFIX_BYTES, MAX_FRAME_BYTES};

mod server;

pub use server::{RelayServer, HANDSHAKE_TIMEOUT, MAX_CONCURRENT_PAIRS};

/// The longest session id the relay accepts, in bytes.
pub const MAX_SESSION_ID_BYTES: usize = 128;

/// How long one relay reachability probe may take.
///
/// A probe only orders the relay set; it must not spend the caller's patience
/// on a relay that is down.
pub const RELAY_PROBE_TIMEOUT: Duration = Duration::from_millis(500);

/// The largest pairing control message, in bytes. It is a session id and a
/// boolean, so this is generous and still bounded.
const MAX_CONTROL_BYTES: usize = 4096;

/// The reply reason for a session that is already paired.
const REASON_BUSY: &str = "session busy";

/// The reply reason for a first client whose wait expired.
const REASON_TIMEOUT: &str = "pair timeout";

/// The reply reason for a session id the relay cannot use.
const REASON_BAD_SESSION: &str = "bad session";

/// Why a relay operation failed.
#[derive(Debug)]
pub enum RelayError {
    /// The TCP transport failed.
    Io(io::ErrorKind),
    /// The pairing control message was not the expected JSON or did not
    /// arrive at all.
    MalformedHandshake(String),
    /// The session id is empty or longer than [`MAX_SESSION_ID_BYTES`].
    BadSessionId(String),
    /// Another pair already owns this session id.
    SessionBusy,
    /// The first client waited past the pair timeout.
    PairTimeout,
    /// The relay refused for a reason this client does not interpret.
    Refused(String),
}

impl std::fmt::Display for RelayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(kind) => write!(f, "the relay transport failed: {kind:?}"),
            Self::MalformedHandshake(message) => {
                write!(f, "not a relay pairing message: {message}")
            }
            Self::BadSessionId(message) => write!(f, "not a relay session id: {message}"),
            Self::SessionBusy => f.write_str("the relay session is already in use"),
            Self::PairTimeout => f.write_str("the relay pair timed out"),
            Self::Refused(reason) => write!(f, "the relay refused: {reason}"),
        }
    }
}

impl std::error::Error for RelayError {}

impl From<io::Error> for RelayError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// The pairing request a client sends first.
#[derive(Debug, Serialize, Deserialize)]
struct PairRequest {
    session: String,
}

/// The relay's answer to a pairing request.
#[derive(Debug, Serialize, Deserialize)]
struct PairReply {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

/// One end of a paired relay splice, before any TLS or framing.
///
/// This type is pairing-only. Use [`RelayClient::connect`], take the stream
/// with [`RelayClient::into_inner`], and run
/// [`RelayTlsSession::for_peer`](crate::relay_tls::RelayTlsSession::for_peer)
/// on it; that is the supported way to move frames through the relay, and the
/// only one that keeps the payload unreadable to the relay.
pub struct RelayClient {
    stream: TcpStream,
}

impl RelayClient {
    /// Whether `relay` accepts a TCP connection, bounded by
    /// [`RELAY_PROBE_TIMEOUT`].
    ///
    /// This is a reachability probe, not a pairing: it opens and drops one
    /// connection. A relay that is up answers it; one that is down costs at
    /// most the bound. It proves nothing about the relay beyond reachability -
    /// the pair still runs pinned TLS inside the splice.
    pub async fn probe(relay: SocketAddr) -> bool {
        match tokio::time::timeout(RELAY_PROBE_TIMEOUT, TcpStream::connect(relay)).await {
            Ok(Ok(stream)) => {
                drop(stream);
                true
            }
            _ => false,
        }
    }

    /// Ask the relay to pair this connection under `session_id`.
    ///
    /// The call returns once the relay says `ok`; the first caller waits
    /// until a second arrives (or the relay's pair timeout expires).
    pub async fn connect(relay: SocketAddr, session_id: &str) -> Result<Self, RelayError> {
        validate_session_id(session_id)?;
        let mut stream = TcpStream::connect(relay).await?;
        // The relay is a latency floor, not a bulk pipe; do not let Nagle
        // hold a small frame behind the next one.
        let _ = stream.set_nodelay(true);
        write_control(
            &mut stream,
            &PairRequest {
                session: session_id.to_owned(),
            },
        )
        .await?;
        let reply: PairReply = read_control(&mut stream).await?;
        if reply.ok {
            return Ok(Self { stream });
        }
        match reply.reason.as_deref() {
            Some(REASON_BUSY) => Err(RelayError::SessionBusy),
            Some(REASON_TIMEOUT) => Err(RelayError::PairTimeout),
            Some(REASON_BAD_SESSION) => Err(RelayError::BadSessionId(
                "the relay rejected the session id".to_owned(),
            )),
            Some(other) => Err(RelayError::Refused(other.to_owned())),
            None => Err(RelayError::Refused(
                "the relay refused without a reason".to_owned(),
            )),
        }
    }

    /// Send one frame through the splice, in the clear.
    ///
    /// Crate-private on purpose: this is the plaintext path, and the relay
    /// can read it. Production code must use
    /// [`RelayTlsSession::for_peer`](crate::relay_tls::RelayTlsSession::for_peer)
    /// over [`RelayClient::into_inner`]. Tests in this module use this to
    /// prove the splice forwards opaque bodies.
    #[cfg(test)]
    pub(crate) async fn send(&mut self, frame: &Frame) -> Result<(), FrameError> {
        frame::write(&mut self.stream, frame).await
    }

    /// Read one frame from the splice, in the clear.
    ///
    /// [`FrameError::Closed`] means the peer (or the relay) closed the
    /// splice at a frame boundary. Crate-private for the same reason as
    /// [`RelayClient::send`].
    #[cfg(test)]
    pub(crate) async fn recv(&mut self) -> Result<Frame, FrameError> {
        frame::read(&mut self.stream).await
    }

    /// Close this end of the splice; the peer sees `Closed`.
    #[cfg(test)]
    pub(crate) async fn close(&mut self) -> io::Result<()> {
        self.stream.shutdown().await
    }

    /// Take the underlying stream, after the pairing handshake.
    ///
    /// The stream is raw bytes at a frame boundary. Run
    /// [`RelayTlsSession::for_peer`](crate::relay_tls::RelayTlsSession::for_peer)
    /// on it to move frames; writing frames directly would hand them to the
    /// relay in the clear.
    pub fn into_inner(self) -> TcpStream {
        self.stream
    }
}

/// Forward length-prefixed bodies without interpreting them.
///
/// This is the function that makes the relay opaque: it owns a four-byte
/// prefix and a byte vector, and it never asks what kind of frame the body
/// is. The cap is checked before the vector is allocated.
async fn copy_frames<R, W>(reader: &mut R, writer: &mut W) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    while let Some(body) = read_frame_body(reader, MAX_FRAME_BYTES).await? {
        write_frame_body(writer, &body).await?;
    }
    Ok(())
}

/// Read one length-prefixed body, or `None` at a clean frame boundary.
///
/// The length is capped **before** the body buffer exists, so a peer cannot
/// announce four gigabytes and make the relay allocate it.
async fn read_frame_body<R>(reader: &mut R, max: usize) -> io::Result<Option<Vec<u8>>>
where
    R: AsyncRead + Unpin,
{
    let mut prefix = [0u8; LENGTH_PREFIX_BYTES];
    let mut filled = 0;
    while filled < prefix.len() {
        match reader.read(&mut prefix[filled..]).await {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "a frame prefix ended in the middle",
                ))
            }
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    let length = u32::from_be_bytes(prefix) as usize;
    if length > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a frame announced {length} bytes; the cap is {max}"),
        ));
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).await?;
    Ok(Some(body))
}

/// Write one length-prefixed body unchanged.
async fn write_frame_body<W>(writer: &mut W, body: &[u8]) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    writer.write_all(&(body.len() as u32).to_be_bytes()).await?;
    writer.write_all(body).await?;
    writer.flush().await
}

/// Read one pairing control message.
async fn read_control<T>(reader: &mut TcpStream) -> Result<T, RelayError>
where
    T: serde::de::DeserializeOwned,
{
    let body = read_frame_body(reader, MAX_CONTROL_BYTES)
        .await?
        .ok_or_else(|| {
            RelayError::MalformedHandshake("the control stream ended before a message".to_owned())
        })?;
    serde_json::from_slice(&body).map_err(|error| RelayError::MalformedHandshake(error.to_string()))
}

/// Write one pairing control message.
async fn write_control<T>(writer: &mut TcpStream, value: &T) -> Result<(), RelayError>
where
    T: Serialize,
{
    let body = serde_json::to_vec(value)
        .map_err(|error| RelayError::MalformedHandshake(error.to_string()))?;
    write_frame_body(writer, &body).await?;
    Ok(())
}

/// Answer a pairing request.
async fn write_reply(
    writer: &mut TcpStream,
    ok: bool,
    reason: Option<&str>,
) -> Result<(), RelayError> {
    write_control(
        writer,
        &PairReply {
            ok,
            reason: reason.map(str::to_owned),
        },
    )
    .await
}

/// Refuse a session id the relay cannot key a table on.
fn validate_session_id(session: &str) -> Result<(), RelayError> {
    if session.is_empty() {
        return Err(RelayError::BadSessionId(
            "a session id must not be empty".to_owned(),
        ));
    }
    if session.len() > MAX_SESSION_ID_BYTES {
        return Err(RelayError::BadSessionId(format!(
            "a session id is at most {MAX_SESSION_ID_BYTES} bytes; this one is {}",
            session.len()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Start a relay on an ephemeral loopback port and return its address.
    async fn started(pair_timeout: Duration) -> SocketAddr {
        let server = RelayServer::bind("127.0.0.1:0", pair_timeout)
            .await
            .expect("a relay");
        let address = server.local_addr();
        tokio::spawn(async move { server.run().await });
        address
    }

    /// Connect two clients with the same session id, concurrently.
    async fn paired(address: SocketAddr) -> (RelayClient, RelayClient) {
        let (first, second) = tokio::join!(
            RelayClient::connect(address, "echo"),
            RelayClient::connect(address, "echo"),
        );
        (
            first.expect("the first client pairs"),
            second.expect("the second client pairs"),
        )
    }

    #[tokio::test]
    async fn two_clients_pair_and_echo_a_frame() {
        let address = started(Duration::from_secs(5)).await;
        let (mut first, mut second) = paired(address).await;

        let frame = Frame {
            kind: frame::Kind::Req,
            id: 7,
            payload: json!({"echo": "hello"}),
        };
        first.send(&frame).await.expect("a frame to the relay");
        assert_eq!(second.recv().await.expect("the frame arrives"), frame);

        second.send(&frame).await.expect("a frame to the relay");
        assert_eq!(first.recv().await.expect("the echo arrives"), frame);
    }

    /// **THE SPLICE APPLIES BACKPRESSURE; IT DOES NOT BUFFER A SLOW READER'S TRAFFIC.** A writer
    /// that keeps sending while its peer never reads must block once the bounded splice (relay
    /// copy buffer + socket windows) is full, instead of queueing frames unboundedly in memory.
    /// Once the peer drains, every frame arrives, in order: the traffic waited, it was not lost.
    #[tokio::test]
    async fn a_slow_reader_applies_backpressure_through_the_relay() {
        const FRAMES: usize = 64;
        let address = started(Duration::from_secs(5)).await;
        let (writer, mut reader) = paired(address).await;

        let frame = Arc::new(Frame {
            kind: frame::Kind::Req,
            id: 7,
            payload: json!({ "chunk": "x".repeat(512 * 1024) }),
        });
        // More bytes than any splice's buffers can absorb: an unbounded relay would finish this
        // loop immediately, a bounded one parks the writer until the reader takes the data.
        let sending = {
            let frame = Arc::clone(&frame);
            tokio::spawn(async move {
                let mut writer = writer;
                for _ in 0..FRAMES {
                    writer
                        .send(&frame)
                        .await
                        .expect("the relay accepts a frame");
                }
                writer
            })
        };
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(
            !sending.is_finished(),
            "the writer must block once the unread traffic fills the bounded splice"
        );

        for index in 0..FRAMES {
            let received = tokio::time::timeout(Duration::from_secs(10), reader.recv())
                .await
                .expect("the drained frame arrives in time")
                .expect("a frame");
            assert_eq!(received, *frame, "frame {index} is the one that was sent");
        }
        tokio::time::timeout(Duration::from_secs(10), sending)
            .await
            .expect("the writer finishes once the reader drains")
            .expect("the writer task did not panic");
    }

    #[tokio::test]
    async fn a_waiter_that_disconnects_does_not_poison_the_next_pair() {
        let address = started(Duration::from_secs(5)).await;

        // A client asks for a session and then goes away before anyone pairs.
        let mut ghost = TcpStream::connect(address).await.expect("a connection");
        write_control(
            &mut ghost,
            &PairRequest {
                session: "ghost".to_owned(),
            },
        )
        .await
        .expect("the ghost asks for a pairing");
        drop(ghost);
        // Let the relay observe the EOF and release the slot. Without that,
        // the first real client claims the ghost's slot and is handed to a
        // task whose socket is already gone.
        tokio::time::sleep(Duration::from_millis(100)).await;

        let (first, second) = tokio::join!(
            RelayClient::connect(address, "ghost"),
            RelayClient::connect(address, "ghost"),
        );
        let mut first = first.expect("the first real client pairs");
        let mut second = second.expect("the second real client pairs");

        let frame = Frame {
            kind: frame::Kind::Ping,
            id: 17,
            payload: json!({"after": "the ghost"}),
        };
        first.send(&frame).await.expect("the frame is sent");
        assert_eq!(
            second.recv().await.expect("the frame arrives"),
            frame,
            "two real clients must pair with each other, not with a dead slot"
        );
    }

    #[tokio::test]
    async fn a_third_client_with_the_same_session_is_refused() {
        let address = started(Duration::from_secs(5)).await;
        let (_first, _second) = paired(address).await;

        let third = RelayClient::connect(address, "echo").await;
        assert!(
            matches!(third, Err(RelayError::SessionBusy)),
            "a third client must not take a live session: {:?}",
            third.err()
        );
    }

    #[tokio::test]
    async fn when_one_side_closes_the_other_sees_closed() {
        let address = started(Duration::from_secs(5)).await;
        let (mut first, mut second) = paired(address).await;

        first.close().await.expect("closing the first side");
        let closed = tokio::time::timeout(Duration::from_secs(2), second.recv())
            .await
            .expect("the relay must close the other side");
        assert_eq!(closed, Err(FrameError::Closed));
    }

    #[tokio::test]
    async fn a_lone_client_times_out_at_the_pair_timeout() {
        let address = started(Duration::from_millis(50)).await;
        let result = RelayClient::connect(address, "alone").await;
        assert!(
            matches!(result, Err(RelayError::PairTimeout)),
            "a lone client must time out: {:?}",
            result.err()
        );
    }

    #[tokio::test]
    async fn a_binary_payload_round_trips_byte_for_byte() {
        let address = started(Duration::from_secs(5)).await;
        let (mut first, mut second) = paired(address).await;
        let bytes: Vec<u8> = (0u8..=255).collect();
        let frame = Frame {
            kind: frame::Kind::Stream,
            id: 11,
            payload: json!(bytes),
        };
        first.send(&frame).await.expect("the binary frame");
        let received = second.recv().await.expect("the binary frame arrives");
        assert_eq!(received, frame);
    }

    #[tokio::test]
    async fn the_relay_forwards_bytes_it_cannot_parse() {
        // The strongest form of "no payload parsing": the body is not JSON,
        // not UTF-8, and not a `Frame`. A relay that deserialized payloads
        // could not pass it through byte for byte.
        let address = started(Duration::from_secs(5)).await;
        let mut first = TcpStream::connect(address).await.expect("a connection");
        let mut second = TcpStream::connect(address).await.expect("a connection");

        // Send both requests before reading either reply: whichever arrives
        // first waits, and the other pairs with it.
        write_control(
            &mut first,
            &PairRequest {
                session: "raw".to_owned(),
            },
        )
        .await
        .expect("the first request");
        write_control(
            &mut second,
            &PairRequest {
                session: "raw".to_owned(),
            },
        )
        .await
        .expect("the second request");
        let first_reply: PairReply = read_control(&mut first).await.expect("the first reply");
        let second_reply: PairReply = read_control(&mut second).await.expect("the second reply");
        assert!(first_reply.ok && second_reply.ok);

        let body = vec![0xff, 0x00, 0xfe, b'{', b'"', 0x80, 0x01];
        write_frame_body(&mut first, &body)
            .await
            .expect("an arbitrary body");
        let forwarded = read_frame_body(&mut second, MAX_FRAME_BYTES)
            .await
            .expect("the relay's copy")
            .expect("a body");
        assert_eq!(forwarded, body);
    }

    /// The suffix is part of the opaque session name, not something the relay
    /// parses: a pair that names a relay other than this one still pairs here.
    #[tokio::test]
    async fn the_relay_forwards_the_suffix_as_opaque_bytes() {
        let address = started(Duration::from_secs(5)).await;
        let session = "0123456789abcdef0123456789abcdef@10.1.2.3:9999";
        let (first, second) = tokio::join!(
            RelayClient::connect(address, session),
            RelayClient::connect(address, session),
        );
        let mut first = first.expect("the first client pairs");
        let mut second = second.expect("the second client pairs");

        let frame = Frame {
            kind: frame::Kind::Req,
            id: 9,
            payload: json!({"echo": "suffix"}),
        };
        first.send(&frame).await.expect("a frame to the relay");
        assert_eq!(second.recv().await.expect("the frame arrives"), frame);
    }

    /// An old target ignores the suffix and pairs on its primary relay with
    /// the whole string as the name: when the suffix names that relay, both
    /// ends use the same name and the splice opens.
    #[tokio::test]
    async fn an_old_target_pairs_on_the_primary_with_a_suffixed_id() {
        let address = started(Duration::from_secs(5)).await;
        let session = format!("0123456789abcdef0123456789abcdef@{address}");
        let (requester, target) = tokio::join!(
            RelayClient::connect(address, &session),
            RelayClient::connect(address, &session),
        );
        let mut requester = requester.expect("the requester pairs");
        let mut target = target.expect("the target pairs");

        let frame = Frame {
            kind: frame::Kind::Req,
            id: 10,
            payload: json!({"echo": "legacy-target"}),
        };
        requester.send(&frame).await.expect("a frame to the relay");
        assert_eq!(target.recv().await.expect("the frame arrives"), frame);
    }

    /// The grammar's worst case is under the cap; one byte over is refused
    /// before a connection is attempted.
    #[tokio::test]
    async fn a_session_id_over_128_bytes_is_refused() {
        let too_long = "a".repeat(MAX_SESSION_ID_BYTES + 1);
        // Port 1 on loopback would refuse a connection anyway; the assertion
        // is that the id is rejected first, as `BadSessionId`.
        let Err(error) =
            RelayClient::connect("127.0.0.1:1".parse().expect("an address"), &too_long).await
        else {
            panic!("a session id over the cap must not pair");
        };
        assert!(
            matches!(error, RelayError::BadSessionId(_)),
            "expected BadSessionId, got {error:?}"
        );
    }

    /// A probe is a bounded TCP connect: a listener answers it, a closed port
    /// does not.
    #[tokio::test]
    async fn a_probe_reports_a_listening_relay_and_a_refused_address() {
        let address = started(Duration::from_secs(5)).await;
        assert!(RelayClient::probe(address).await);

        let closed = {
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("a loopback listener");
            listener.local_addr().expect("the bound address")
        };
        assert!(!RelayClient::probe(closed).await);
    }
}
