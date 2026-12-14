//! The mesh endpoint: a QUIC endpoint whose handshake proves the peer's key.
//!
//! There are two different questions, answered at two different layers:
//!
//! - **Is this the peer I dialed?** The client pins the server's certificate.
//!   The comparison happens in the verifier, on the certificate rustls
//!   actually received — the one place where a wrong address becomes a failed
//!   handshake instead of a connection to the wrong machine.
//! - **Who dialed the server?** TLS does not answer that: one server endpoint
//!   serves many peers, and a per-connection client pin cannot live in the
//!   server's TLS configuration. The server sends a fresh
//!   [`Challenge`](crate::hello::Challenge) as its first frame; the dialer
//!   answers with a signed [`Hello`](crate::hello::Hello) that echoes it. The
//!   server resolves its `peer_id_hex` through a [`PinResolver`], checks the
//!   echo in constant time, and verifies the signature **before any other
//!   frame**. The challenge is fresh per connection, so a recorded hello is
//!   useless on a later one.
//!
//! A missing pin is [`EndpointError::MissingPin`], never an accept-all
//! verifier.

use std::net::SocketAddr;
use std::time::Duration;

use crate::frame::{self, FrameError};
use crate::hello::{Challenge, Hello, HelloError, PinResolver, PublicKey};
use crate::keys::Identity;

/// The mesh wire version.
///
/// Version 2 is the server challenge: the accepting side sends a
/// [`Challenge`] first and the dialer signs it, replacing version 1's signed
/// nonce. **Version 3 binds that signature to the TLS channel**: the signed
/// message carries the connection's exporter, so a hello made on one
/// connection cannot authenticate another. A change to the frame or hello wire
/// bumps this and [`ALPN`].
pub const PROTOCOL_VERSION: u32 = 3;

/// The ALPN the mesh speaks. A peer that does not offer it is not a mesh peer.
/// The name carries [`PROTOCOL_VERSION`].
pub const ALPN: &[u8] = b"summrise/mesh/3";

/// The name given to the TLS stack. It is not authenticated — the pin is — but
/// QUIC's TLS layer insists on one.
pub const SERVER_NAME: &str = "summrise-mesh";

/// The QUIC error code a server uses when it refuses a hello.
pub const HELLO_REFUSED: u32 = 1;

/// Why an endpoint could not be built or a peer could not be reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndpointError {
    /// No peer key was supplied. A verifier without a pin does not exist.
    MissingPin,
    /// The certificate could not be built or did not carry an Ed25519 key.
    Certificate(String),
    /// The TLS configuration was refused.
    Config(String),
    /// Binding or connecting failed at the socket layer.
    Io(std::io::ErrorKind),
    /// The handshake was refused — including a pin mismatch.
    Handshake(String),
    /// Opening or accepting a QUIC stream failed.
    Stream(String),
    /// The connection did not authenticate within its handshake deadline.
    HandshakeTimeout,
    /// The endpoint has shut down and will accept no more connections.
    Closed,
    /// A frame could not be read or written.
    Frame(FrameError),
    /// The first client frame was not an acceptable hello.
    Hello(HelloError),
    /// The TLS exporter that binds a hello to its connection could not be derived.
    Exporter(String),
}

impl std::fmt::Display for EndpointError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingPin => f.write_str("a peer pin is required; refusing to accept any key"),
            Self::Certificate(message) => write!(f, "the mesh certificate is unusable: {message}"),
            Self::Config(message) => write!(f, "the mesh TLS configuration is unusable: {message}"),
            Self::Io(kind) => write!(f, "the mesh socket failed: {kind:?}"),
            Self::Handshake(message) => write!(f, "the mesh handshake failed: {message}"),
            Self::Stream(message) => write!(f, "the mesh stream failed: {message}"),
            Self::HandshakeTimeout => f.write_str("the mesh handshake deadline expired"),
            Self::Closed => f.write_str("the mesh endpoint is closed"),
            Self::Frame(error) => write!(f, "{error}"),
            Self::Hello(error) => write!(f, "{error}"),
            Self::Exporter(message) => write!(f, "the mesh connection binding failed: {message}"),
        }
    }
}

impl std::error::Error for EndpointError {}

impl From<std::io::Error> for EndpointError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind())
    }
}

impl From<FrameError> for EndpointError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

impl From<HelloError> for EndpointError {
    fn from(error: HelloError) -> Self {
        Self::Hello(error)
    }
}

mod tls;

pub use tls::{
    client_config, rustls_client_config, rustls_client_config_pins, rustls_client_config_with_alpn,
    rustls_server_config, rustls_server_config_with_alpn, server_config,
};

mod verifier;

pub use verifier::{is_pin_mismatch, peer_key_matches, PinMismatchError, PinnedServerVerifier};

mod peer_session;

pub use peer_session::PeerSession;

pub(crate) use peer_session::connection_binding;

/// A QUIC endpoint carrying one identity.
///
/// It is [`Clone`]: every clone is another handle to the same socket and the
/// same server configuration, which is what lets an accept loop hand one
/// connection at a time to a task without moving the endpoint.
#[derive(Clone)]
pub struct MeshEndpoint {
    endpoint: quinn::Endpoint,
    identity: Identity,
}

impl MeshEndpoint {
    /// Bind a client-side endpoint. It dials; it has no server configuration.
    pub fn client(identity: Identity, bind: SocketAddr) -> Result<Self, EndpointError> {
        let endpoint = quinn::Endpoint::client(bind)?;
        Ok(Self { endpoint, identity })
    }

    /// Bind a server-side endpoint. It presents its certificate and learns
    /// each client's identity from the signed hello.
    pub fn server(identity: Identity, bind: SocketAddr) -> Result<Self, EndpointError> {
        let socket = std::net::UdpSocket::bind(bind)?;
        Self::server_with_socket(identity, socket)
    }

    /// Build a server-side endpoint on a socket the caller already bound and
    /// used — the seam a STUN exchange needs.
    ///
    /// The socket is handed to quinn unchanged. A NAT mapping belongs to the
    /// socket's 5-tuple, so a reflection asked on any other socket would name
    /// a port QUIC does not own; the caller asks on this one, then passes it
    /// here. quinn's runtime switches the socket to non-blocking mode when it
    /// takes ownership.
    pub fn server_with_socket(
        identity: Identity,
        socket: std::net::UdpSocket,
    ) -> Result<Self, EndpointError> {
        let config = server_config(&identity)?;
        let runtime = quinn::default_runtime().ok_or_else(|| {
            EndpointError::Config("no async runtime is running for the QUIC endpoint".to_owned())
        })?;
        let endpoint = quinn::Endpoint::new(
            quinn::EndpointConfig::default(),
            Some(config),
            socket,
            runtime,
        )?;
        Ok(Self { endpoint, identity })
    }

    /// The socket the endpoint actually bound (the port is real after `:0`).
    pub fn local_addr(&self) -> Result<SocketAddr, EndpointError> {
        self.endpoint.local_addr().map_err(Into::into)
    }

    /// The identity this endpoint presents.
    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Connect to `peer`, accepting only a certificate carrying `pin`.
    ///
    /// This is the **transport** connection. A server that calls
    /// [`MeshEndpoint::accept_authenticated`] will refuse it until its first
    /// frame is a valid hello; use [`MeshEndpoint::connect_authenticated`]
    /// unless a test needs to send a deliberately bad first frame.
    pub async fn connect(
        &self,
        peer: SocketAddr,
        pin: Option<PublicKey>,
    ) -> Result<quinn::Connection, EndpointError> {
        let config = client_config(pin)?;
        let connecting = self
            .endpoint
            .connect_with(config, peer, SERVER_NAME)
            .map_err(|error| EndpointError::Handshake(error.to_string()))?;
        connecting
            .await
            .map_err(|error| EndpointError::Handshake(error.to_string()))
    }

    /// Accept one transport connection.
    ///
    /// **Hold the returned `Connection`.** Dropping the last handle closes
    /// the connection with an application close (code 0) — quinn's rule, not
    /// this wrapper's.
    pub async fn accept(&self) -> Result<quinn::Connection, EndpointError> {
        let incoming = self.endpoint.accept().await.ok_or(EndpointError::Closed)?;
        incoming
            .await
            .map_err(|error| EndpointError::Handshake(error.to_string()))
    }

    /// Connect, accept the server's session stream, read its challenge, and
    /// send a freshly signed hello that answers it.
    ///
    /// The hello is written before this returns, so the server can verify it
    /// before the caller sends anything else.
    pub async fn connect_authenticated(
        &self,
        peer: SocketAddr,
        pin: Option<PublicKey>,
        peer_id: &str,
    ) -> Result<PeerSession, EndpointError> {
        let Some(peer_key) = pin else {
            return Err(EndpointError::MissingPin);
        };
        let connection = self.connect(peer, Some(peer_key)).await?;
        let binding = connection_binding(&connection)?;

        // The server opens the stream and speaks first on it. Nothing is
        // signed until this connection's challenge has been read, so a hello
        // can never be lifted from another connection.
        let (mut send, mut recv) = connection
            .accept_bi()
            .await
            .map_err(|error| EndpointError::Stream(error.to_string()))?;
        let first = frame::read(&mut recv).await?;
        let challenge = Challenge::from_frame(&first)?;
        let hello = Hello::sign(&self.identity, peer_id, &challenge, &binding);
        frame::write(&mut send, &hello.to_frame()?).await?;
        Ok(PeerSession {
            connection,
            peer: peer_key,
            hello,
            send,
            recv,
        })
    }

    /// Accept one incoming connection **without completing its handshake**.
    ///
    /// This is the primitive an accept loop uses when it must not wait for a
    /// stranger: the loop takes one [`quinn::Incoming`] per iteration and
    /// hands it to [`MeshEndpoint::accept_authenticated_within`] in its own
    /// task, so a connection that never answers cannot block the next.
    pub async fn accept_incoming(&self) -> Result<quinn::Incoming, EndpointError> {
        self.endpoint.accept().await.ok_or(EndpointError::Closed)
    }

    /// Accept a connection, issue a fresh challenge, and accept only a hello
    /// that echoes it and verifies against the pin the resolver returns.
    ///
    /// The challenge is written before the first frame is read, so the dialer
    /// has this connection's fresh value and nothing it recorded earlier can
    /// answer for it. A non-hello first frame, an unknown peer, a wrong or
    /// missing echo and a bad signature all close the connection and return
    /// [`EndpointError::Hello`]. The check happens before any other frame is
    /// read.
    ///
    /// The returned stream **is** the authenticated session. A second stream
    /// opened on the same connection is outside the hello's coverage; serve
    /// only the stream returned here.
    ///
    /// There is no deadline here: a caller that accepts strangers should use
    /// [`MeshEndpoint::accept_authenticated_within`] (or
    /// [`MeshEndpoint::accept_incoming`] plus that method), because this call
    /// waits for the hello on the one connection it was given.
    pub async fn accept_authenticated(
        &self,
        resolver: &dyn PinResolver,
    ) -> Result<PeerSession, EndpointError> {
        let connection = self.accept().await?;
        peer_session::authenticate_connection(connection, resolver).await
    }

    /// Authenticate one already-accepted connection under a deadline that
    /// covers the QUIC handshake, the challenge, the hello and its
    /// verification.
    ///
    /// On expiry the connection is closed explicitly with
    /// [`HELLO_REFUSED`] and [`EndpointError::HandshakeTimeout`] is returned.
    /// The caller can keep the accept loop moving: this future owns one
    /// connection and does not touch any other.
    pub async fn accept_authenticated_within(
        &self,
        incoming: quinn::Incoming,
        resolver: &dyn PinResolver,
        handshake_timeout: Duration,
    ) -> Result<PeerSession, EndpointError> {
        let deadline = tokio::time::Instant::now() + handshake_timeout;

        // `Incoming`'s own Drop refuses the connection, so a stranger that
        // never completes the QUIC handshake is closed too.
        let connection = match tokio::time::timeout_at(deadline, incoming).await {
            Ok(Ok(connection)) => connection,
            Ok(Err(error)) => return Err(EndpointError::Handshake(error.to_string())),
            Err(_) => return Err(EndpointError::HandshakeTimeout),
        };

        // Keep a handle for the close below: the future that fails the
        // deadline is dropped, and dropping a future is not a promise about
        // when its connection closes.
        let close = connection.clone();
        match tokio::time::timeout_at(
            deadline,
            peer_session::authenticate_connection(connection, resolver),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => {
                close.close(HELLO_REFUSED.into(), b"mesh handshake timed out");
                Err(EndpointError::HandshakeTimeout)
            }
        }
    }

    /// Close the endpoint and every connection on it.
    pub fn close(&self, code: u32, reason: &[u8]) {
        self.endpoint.close(code.into(), reason);
    }
}

#[cfg(test)]
mod tests;
