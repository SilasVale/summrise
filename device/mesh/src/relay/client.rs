//! The relay client: pair one TCP connection and hand back the raw stream.
//!
//! [`RelayClient`] is pairing-only: [`RelayClient::connect`] asks the relay to
//! pair under a session id, and [`RelayClient::into_inner`] hands the stream to
//! [`RelayTlsSession::for_peer`](crate::relay_tls::RelayTlsSession::for_peer),
//! the supported way to move frames. The plaintext frame methods exist for the
//! parent module's tests, and [`RelayClient::probe`] is the reachability check.
//!
//! Visibility note (a pure move from `relay.rs`): [`RelayClient`] is
//! re-exported by the parent module, so `relay::RelayClient` and the `lib.rs`
//! re-export keep their paths.

use std::net::SocketAddr;

use tokio::net::TcpStream;

#[cfg(test)]
use std::io;
#[cfg(test)]
use tokio::io::AsyncWriteExt;

#[cfg(test)]
use crate::frame::{self, Frame, FrameError};

use super::{
    read_control, validate_session_id, write_control, PairReply, PairRequest, RelayError,
    REASON_BAD_SESSION, REASON_BUSY, REASON_TIMEOUT, RELAY_PROBE_TIMEOUT,
};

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
