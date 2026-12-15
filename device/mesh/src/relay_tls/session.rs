//! The relayed TLS session: deterministic roles, the pinned handshake, frame I/O.
//!
//! A pure move from `relay_tls.rs`: [`RelayTlsSession::for_peer`] picks the TLS
//! role from the two public keys (the lower key serves, the higher pins),
//! authenticates the client with a signed hello bound to the connection, and
//! then moves frames over the TLS stream. The relay-body bridge stays in the
//! parent module.
//!
//! Visibility note: [`AsyncStream`], [`RelayTlsSession::client`] and
//! [`RelayTlsSession::server`] are `pub(super)` here so the parent module's
//! tests (the private-constructor hatch) keep working.

use std::sync::Arc;

use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::endpoint;
use crate::frame::{self, Frame};
use crate::hello::{
    Challenge, Hello, HelloError, PinResolver, PublicKey, BINDING_BYTES, BINDING_CONTEXT,
    BINDING_LABEL,
};
use crate::keys::Identity;

use super::{relay_duplex, RelayTlsError};

/// The parts of a TLS stream this module uses, as one type.
///
/// tokio-rustls returns a different concrete stream for each role; a session
/// is one type so a caller that is handed a session does not have to know
/// which side it is on. Every operation still goes through rustls, not around
/// it.
pub(super) trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncStream for T {}

/// The TLS role [`RelayTlsSession::for_peer`] assigns from the two keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayTlsRole {
    /// The peer holding the lower public key; it presents the certificate.
    Server,
    /// The peer holding the higher public key; it pins the server.
    Client,
}

/// A TLS session running through a paired relay splice.
pub struct RelayTlsSession {
    stream: Box<dyn AsyncStream>,
    peer: PublicKey,
    hello: Hello,
    role: RelayTlsRole,
}

impl RelayTlsSession {
    /// Pair two peers deterministically: the **lower** public key is the TLS
    /// server, and the higher key pins it.
    ///
    /// The relay's pairing answer carries no arrival order, so this is the
    /// constructor the mesh uses. Both sides pass their own identity and the
    /// key the rendezvous published for the peer; the same `{my, peer}` facts
    /// produce complementary roles, and equal keys are refused.
    ///
    /// The client's hello names it by its public key in hex. `resolver` is the
    /// server's directory for that id: it must map the client's hex key to the
    /// client's key. The caller already has the peer key, so a one-entry
    /// resolver is enough.
    pub async fn for_peer(
        my: &Identity,
        peer: &PublicKey,
        stream: TcpStream,
        resolver: &dyn PinResolver,
    ) -> Result<Self, RelayTlsError> {
        let my_key = my.public_bytes();
        if my_key == *peer {
            return Err(RelayTlsError::SamePeer);
        }
        // Exact bytes, not the hex spelling: case is not part of a key.
        if my_key < *peer {
            Self::server(stream, my.clone(), resolver).await
        } else {
            Self::client(stream, my.clone(), my.public_hex(), Some(*peer)).await
        }
    }

    /// Join a paired splice as the TLS **client**, pin `pin`, read the
    /// server's challenge, and answer it with a freshly signed hello for
    /// `peer_id`.
    ///
    /// Private: [`RelayTlsSession::for_peer`] owns the role decision. Tests
    /// use this directly to exercise one side or to force a wrong role.
    ///
    /// The pin is checked before the handshake starts: `None` is
    /// [`RelayTlsError::MissingPin`], not an accept-any connection. The hello
    /// is written before this returns, so the server can verify it before the
    /// caller sends anything else.
    pub(super) async fn client(
        stream: TcpStream,
        identity: Identity,
        peer_id: impl Into<String>,
        pin: Option<PublicKey>,
    ) -> Result<Self, RelayTlsError> {
        let pin = pin.ok_or(RelayTlsError::MissingPin)?;
        let config = endpoint::rustls_client_config(Some(pin))
            .map_err(|error| RelayTlsError::Config(error.to_string()))?;
        let connector = TlsConnector::from(Arc::new(config));
        // The name is not authenticated — the pin is — but rustls requires
        // one. It is the same name QUIC is given in `endpoint`.
        let server_name = ServerName::try_from(endpoint::SERVER_NAME)
            .map_err(|error| RelayTlsError::Config(error.to_string()))?;
        let mut stream = connector
            .connect(server_name, relay_duplex(stream))
            .await
            .map_err(|error| RelayTlsError::Handshake(error.to_string()))?;

        // THE BINDING IS THE CONNECTION, not the challenge: the two ends of this TLS session derive the
        // same bytes, and a malicious peer that relays a third party's challenge through its own session
        // cannot produce the value this hello is signed over.
        let binding: [u8; BINDING_BYTES] = stream
            .get_ref()
            .1
            .export_keying_material([0u8; BINDING_BYTES], BINDING_LABEL, Some(BINDING_CONTEXT))
            .map_err(|error| RelayTlsError::Exporter(format!("{error:?}")))?;
        // The server speaks first. Nothing is signed until its challenge for
        // this connection has been read, so a hello cannot be lifted from
        // another connection.
        let first = frame::read(&mut stream).await?;
        let challenge = Challenge::from_frame(&first)?;
        let hello = Hello::sign(&identity, peer_id, &challenge, &binding);
        frame::write(&mut stream, &hello.to_frame()?).await?;
        Ok(Self {
            stream: Box::new(stream),
            peer: pin,
            hello,
            role: RelayTlsRole::Client,
        })
    }

    /// Join a paired splice as the TLS **server**, issue a fresh challenge,
    /// and accept only a hello that echoes it and verifies against `resolver`.
    ///
    /// Private: [`RelayTlsSession::for_peer`] owns the role decision.
    ///
    /// The challenge is written before the first frame is read. An unknown
    /// peer, a wrong or missing echo, a bad signature and a non-hello first
    /// frame all close the TLS connection with a close-notify and return
    /// [`RelayTlsError::Hello`]; no application frame is ever delivered.
    pub(super) async fn server(
        stream: TcpStream,
        identity: Identity,
        resolver: &dyn PinResolver,
    ) -> Result<Self, RelayTlsError> {
        let config = endpoint::rustls_server_config(&identity)
            .map_err(|error| RelayTlsError::Config(error.to_string()))?;
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let mut stream = acceptor
            .accept(relay_duplex(stream))
            .await
            .map_err(|error| RelayTlsError::Handshake(error.to_string()))?;

        // BEFORE THE CHALLENGE: the binding is derived from the finished handshake, and the hello that
        // answers this challenge is checked against it.
        let binding: [u8; BINDING_BYTES] = stream
            .get_ref()
            .1
            .export_keying_material([0u8; BINDING_BYTES], BINDING_LABEL, Some(BINDING_CONTEXT))
            .map_err(|error| RelayTlsError::Exporter(format!("{error:?}")))?;
        // The challenge is the whole replay defence: it is fresh for this
        // connection and signed by the answer below.
        let challenge = Challenge::generate();
        frame::write(&mut stream, &challenge.to_frame()?).await?;

        // The first frame is the whole application-layer authentication. It is
        // read before anything else, and the connection is closed if it is
        // not a valid hello for a peer the resolver pins and this challenge.
        let first = frame::read(&mut stream).await?;
        let hello = match Hello::from_frame(&first) {
            Ok(hello) => hello,
            Err(error) => return Err(refuse_hello(stream, error).await),
        };
        let Some(peer) = resolver.resolve(&hello.peer_id_hex) else {
            let peer_id = hello.peer_id_hex.clone();
            return Err(refuse_hello(stream, HelloError::UnknownPeer(peer_id)).await);
        };
        if let Err(error) = hello.verify(&peer, &challenge, &binding) {
            return Err(refuse_hello(stream, error).await);
        }

        Ok(Self {
            stream: Box::new(stream),
            peer,
            hello,
            role: RelayTlsRole::Server,
        })
    }

    /// The role this session holds.
    pub fn role(&self) -> RelayTlsRole {
        self.role
    }

    /// The peer's pinned public key.
    pub fn peer(&self) -> PublicKey {
        self.peer
    }

    /// The hello that authenticated the client.
    pub fn hello(&self) -> &Hello {
        &self.hello
    }

    /// Send one frame over the TLS stream.
    pub async fn send_frame(&mut self, frame: &Frame) -> Result<(), RelayTlsError> {
        frame::write(&mut self.stream, frame)
            .await
            .map_err(Into::into)
    }

    /// Read one frame from the TLS stream.
    pub async fn recv_frame(&mut self) -> Result<Frame, RelayTlsError> {
        frame::read(&mut self.stream).await.map_err(Into::into)
    }

    /// Split this session into independent send and receive halves (C5a-S3).
    ///
    /// A bidirectional stream (frames ups for `Kind::Stream` callers) needs both
    /// directions concurrently: the reader loop and the writer cannot share one
    /// `&mut`. [`tokio::io::split`] shares the one TLS stream behind a poll-time
    /// lock that is taken per `poll_read`/`poll_write` and released between
    /// polls, so a pending read never blocks a write (and vice versa) — the lock
    /// is not held across an `.await` point of either caller.
    pub fn into_split(self) -> (RelaySendHalf, RelayRecvHalf) {
        let (read, write) = tokio::io::split(self.stream);
        (
            RelaySendHalf {
                inner: write,
                peer: self.peer,
            },
            RelayRecvHalf {
                inner: read,
                peer: self.peer,
            },
        )
    }
}

/// The write half of a split [`RelayTlsSession`]: one frame at a time, owned jointly
/// with its [`RelayRecvHalf`] sibling over the same TLS stream.
pub struct RelaySendHalf {
    inner: tokio::io::WriteHalf<Box<dyn AsyncStream>>,
    peer: PublicKey,
}

impl RelaySendHalf {
    /// The peer's pinned public key.
    pub fn peer(&self) -> PublicKey {
        self.peer
    }

    /// Send one frame over the TLS stream.
    pub async fn send_frame(&mut self, frame: &Frame) -> Result<(), RelayTlsError> {
        crate::frame::write(&mut self.inner, frame)
            .await
            .map_err(Into::into)
    }
}

/// The read half of a split [`RelayTlsSession`].
pub struct RelayRecvHalf {
    inner: tokio::io::ReadHalf<Box<dyn AsyncStream>>,
    peer: PublicKey,
}

impl RelayRecvHalf {
    /// The peer's pinned public key.
    pub fn peer(&self) -> PublicKey {
        self.peer
    }

    /// Read one frame from the TLS stream.
    pub async fn recv_frame(&mut self) -> Result<Frame, RelayTlsError> {
        crate::frame::read(&mut self.inner)
            .await
            .map_err(Into::into)
    }
}

/// Close a connection whose hello failed, with a TLS close-notify the peer can
/// see, and return the typed refusal.
async fn refuse_hello<W>(mut stream: W, error: HelloError) -> RelayTlsError
where
    W: AsyncWrite + Unpin,
{
    let _ = stream.shutdown().await;
    RelayTlsError::Hello(error)
}
