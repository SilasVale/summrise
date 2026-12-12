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
use std::sync::Arc;
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, SignatureScheme};

use crate::cert;
use crate::frame::{self, FrameError};
use crate::hello::{
    Challenge, Hello, HelloError, PinResolver, PublicKey, BINDING_BYTES, BINDING_CONTEXT,
    BINDING_LABEL,
};
use crate::keys::{hex_encode, pkcs8_ed25519, Identity, PUBLIC_KEY_BYTES};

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

/// The crypto provider: `ring`, explicitly, so the build never falls through
/// to a platform verifier or a second crypto stack.
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The certificate chain and private key the server presents.
fn server_certificate_and_key(
    identity: &Identity,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), EndpointError> {
    let certificate = cert::self_signed(identity)
        .map_err(|error| EndpointError::Certificate(error.to_string()))?;
    let key = PrivateKeyDer::try_from(pkcs8_ed25519(&identity.private_bytes()))
        .map_err(|error| EndpointError::Config(format!("the identity's key: {error}")))?;
    Ok((vec![certificate], key))
}

/// Build the rustls client configuration: pin the server, present no client
/// certificate.
///
/// `None` is a typed error. An "accept any certificate" verifier is not
/// constructible in this module.
pub fn rustls_client_config(
    pinned: Option<PublicKey>,
) -> Result<rustls::ClientConfig, EndpointError> {
    rustls_client_config_with_alpn(pinned, ALPN)
}

/// Build the rustls client configuration with an explicit ALPN.
///
/// [`rustls_client_config`] is this with the mesh [`ALPN`]; a client of the
/// broker's HTTPS control plane offers `http/1.1` instead.
pub fn rustls_client_config_with_alpn(
    pinned: Option<PublicKey>,
    alpn: &[u8],
) -> Result<rustls::ClientConfig, EndpointError> {
    match pinned {
        Some(pin) => rustls_client_config_pins(&[pin], alpn),
        None => Err(EndpointError::MissingPin),
    }
}

/// Build the rustls client configuration for a pin **set**: a rotation trusts
/// the broker's current key and its next one.
///
/// An empty set is [`EndpointError::MissingPin`]. There is no CA verifier and
/// no hostname check: the pins are the whole trust anchor.
pub fn rustls_client_config_pins(
    pins: &[PublicKey],
    alpn: &[u8],
) -> Result<rustls::ClientConfig, EndpointError> {
    let verifier = Arc::new(PinnedServerVerifier::with_pins(pins.iter().copied())?);
    let mut config = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| EndpointError::Config(error.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.alpn_protocols = vec![alpn.to_vec()];
    Ok(config)
}

/// Build the rustls server configuration: present our certificate only.
///
/// The client's identity is established by the signed hello at the
/// application layer, because one server endpoint serves many peers and a
/// client pin cannot be a constant in the server's TLS configuration.
pub fn rustls_server_config(identity: &Identity) -> Result<rustls::ServerConfig, EndpointError> {
    rustls_server_config_with_alpn(identity, ALPN)
}

/// Build the rustls server configuration with an explicit ALPN.
///
/// [`rustls_server_config`] is this with the mesh [`ALPN`]; the broker's TLS
/// listener offers `http/1.1`.
pub fn rustls_server_config_with_alpn(
    identity: &Identity,
    alpn: &[u8],
) -> Result<rustls::ServerConfig, EndpointError> {
    let (chain, key) = server_certificate_and_key(identity)?;
    let mut config = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| EndpointError::Config(error.to_string()))?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|error| EndpointError::Config(error.to_string()))?;
    config.alpn_protocols = vec![alpn.to_vec()];
    Ok(config)
}

/// The quinn client configuration, derived from [`rustls_client_config`].
pub fn client_config(pinned: Option<PublicKey>) -> Result<quinn::ClientConfig, EndpointError> {
    let crypto = rustls_client_config(pinned)?;
    let quic = quinn::crypto::rustls::QuicClientConfig::try_from(crypto)
        .map_err(|error| EndpointError::Config(format!("QUIC refuses the TLS config: {error}")))?;
    Ok(quinn::ClientConfig::new(Arc::new(quic)))
}

/// The quinn server configuration, derived from [`rustls_server_config`].
pub fn server_config(identity: &Identity) -> Result<quinn::ServerConfig, EndpointError> {
    let crypto = rustls_server_config(identity)?;
    let quic = quinn::crypto::rustls::QuicServerConfig::try_from(crypto)
        .map_err(|error| EndpointError::Config(format!("QUIC refuses the TLS config: {error}")))?;
    Ok(quinn::ServerConfig::with_crypto(Arc::new(quic)))
}

/// A pinned server-certificate verifier.
pub struct PinnedServerVerifier {
    pins: Vec<[u8; PUBLIC_KEY_BYTES]>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl PinnedServerVerifier {
    /// Pin exactly one public key.
    pub fn new(pinned: Option<PublicKey>) -> Result<Self, EndpointError> {
        match pinned {
            Some(pin) => Self::with_pins([pin]),
            None => Err(EndpointError::MissingPin),
        }
    }

    /// Pin a whole set: during a rotation both the current and the next key
    /// are trusted.
    ///
    /// An empty set is [`EndpointError::MissingPin`], never an accept-any
    /// verifier.
    pub fn with_pins(pins: impl IntoIterator<Item = PublicKey>) -> Result<Self, EndpointError> {
        let pins: Vec<PublicKey> = pins.into_iter().collect();
        if pins.is_empty() {
            return Err(EndpointError::MissingPin);
        }
        Ok(Self {
            pins,
            provider: provider(),
        })
    }

    /// The keys this verifier accepts.
    pub fn pins(&self) -> &[PublicKey] {
        &self.pins
    }
}

impl std::fmt::Debug for PinnedServerVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinnedServerVerifier")
            .field(
                "pins",
                &self
                    .pins
                    .iter()
                    .map(|pin| hex_encode(pin))
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl ServerCertVerifier for PinnedServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        // THE PIN IS ENFORCED HERE, on the certificate rustls actually
        // received, against every key the client trusts. A check anywhere else
        // would be decoration.
        if self
            .pins
            .iter()
            .any(|pinned| peer_key_matches(end_entity, pinned))
        {
            Ok(ServerCertVerified::assertion())
        } else {
            // The marker, not a message string, is what a caller matches on:
            // a pin mismatch has to stay distinguishable from every other
            // handshake failure after rustls has wrapped it.
            Err(TlsError::InvalidCertificate(
                rustls::CertificateError::Other(rustls::OtherError(Arc::new(PinMismatchError))),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// The verifier's refusal marker: the certificate rustls received did not
/// carry any pinned key.
///
/// It is carried inside
/// `rustls::Error::InvalidCertificate(CertificateError::Other(..))`, so a
/// caller can name a pin mismatch with [`is_pin_mismatch`] instead of matching
/// on an error message.
#[derive(Debug)]
pub struct PinMismatchError;

impl std::fmt::Display for PinMismatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the server's certificate does not carry a pinned public key")
    }
}

impl std::error::Error for PinMismatchError {}

/// Whether `error` is [`PinnedServerVerifier`]'s pin mismatch, as opposed to
/// any other TLS failure (a plaintext peer, a closed connection, a bad record).
pub fn is_pin_mismatch(error: &std::io::Error) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = error
        .get_ref()
        .map(|inner| inner as &(dyn std::error::Error + 'static));
    while let Some(error) = current {
        if let Some(rustls::Error::InvalidCertificate(rustls::CertificateError::Other(other))) =
            error.downcast_ref::<rustls::Error>()
        {
            return other.0.downcast_ref::<PinMismatchError>().is_some();
        }
        current = error.source();
    }
    false
}

/// Does the certificate carry exactly `pinned`?
///
/// The comparison does not stop at the first differing byte; a pin's prefix is
/// not something timing should reveal.
pub fn peer_key_matches(cert: &CertificateDer<'_>, pinned: &PublicKey) -> bool {
    let Ok(public) = cert::public_key(cert) else {
        return false;
    };
    let mut difference = 0u8;
    for (received, expected) in public.iter().zip(pinned.iter()) {
        difference |= received ^ expected;
    }
    difference == 0
}

/// Close a connection that failed the hello check, with a reason the peer can
/// see, and return the typed refusal.
fn refuse_hello(connection: &quinn::Connection, error: HelloError) -> EndpointError {
    connection.close(HELLO_REFUSED.into(), b"mesh hello refused");
    EndpointError::Hello(error)
}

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
        Self::authenticate_connection(connection, resolver).await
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
            Self::authenticate_connection(connection, resolver),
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

    /// The challenge/hello exchange on one accepted connection.
    async fn authenticate_connection(
        connection: quinn::Connection,
        resolver: &dyn PinResolver,
    ) -> Result<PeerSession, EndpointError> {
        // The server opens the bidirectional stream and speaks first on it.
        // The challenge is the whole replay defence: it is fresh for this
        // connection and signed by the answer below.
        let (mut send, mut recv) = connection
            .open_bi()
            .await
            .map_err(|error| EndpointError::Stream(error.to_string()))?;
        // BEFORE THE CHALLENGE: the binding is derived from a finished handshake, and the hello that
        // answers this challenge will be checked against it.
        let binding = connection_binding(&connection)?;
        let challenge = Challenge::generate();
        frame::write(&mut send, &challenge.to_frame()?).await?;

        // The first frame from the client is the application-layer
        // authentication. A non-hello, an unknown peer, a wrong echo, or a bad
        // signature closes the connection before anything else is read.
        let first = frame::read(&mut recv).await?;
        let hello = match Hello::from_frame(&first) {
            Ok(hello) => hello,
            Err(error) => return Err(refuse_hello(&connection, error)),
        };
        let Some(peer) = resolver.resolve(&hello.peer_id_hex) else {
            return Err(refuse_hello(
                &connection,
                HelloError::UnknownPeer(hello.peer_id_hex.clone()),
            ));
        };
        if let Err(error) = hello.verify(&peer, &challenge, &binding) {
            return Err(refuse_hello(&connection, error));
        }

        Ok(PeerSession {
            connection,
            peer,
            hello,
            send,
            recv,
        })
    }

    /// Close the endpoint and every connection on it.
    pub fn close(&self, code: u32, reason: &[u8]) {
        self.endpoint.close(code.into(), reason);
    }
}

/// An authenticated peer session: the connection, the resolved peer key, the
/// client's hello, and the bidirectional stream both sides already have.
#[derive(Debug)]
pub struct PeerSession {
    connection: quinn::Connection,
    peer: PublicKey,
    hello: Hello,
    send: quinn::SendStream,
    recv: quinn::RecvStream,
}

impl PeerSession {
    /// The peer's pinned public key.
    pub fn peer(&self) -> PublicKey {
        self.peer
    }

    /// The hello that authenticated this session.
    pub fn hello(&self) -> &Hello {
        &self.hello
    }

    /// The underlying QUIC connection.
    pub fn connection(&self) -> &quinn::Connection {
        &self.connection
    }

    /// The send half of the session stream.
    pub fn send(&mut self) -> &mut quinn::SendStream {
        &mut self.send
    }

    /// The receive half of the session stream.
    pub fn recv(&mut self) -> &mut quinn::RecvStream {
        &mut self.recv
    }

    /// Consume the session into its parts, keeping the connection alive.
    pub fn into_parts(
        self,
    ) -> (
        quinn::Connection,
        PublicKey,
        Hello,
        quinn::SendStream,
        quinn::RecvStream,
    ) {
        (self.connection, self.peer, self.hello, self.send, self.recv)
    }
}

/// Derive the hello binding from a QUIC connection's TLS session.
///
/// Both ends call this with the same label and context and get the same 32 bytes; any other connection
/// (the malicious peer's own, for instance) gets different ones. The handshake is complete by the time
/// this is called, which is what the exporter requires.
pub(crate) fn connection_binding(
    connection: &quinn::Connection,
) -> Result<[u8; BINDING_BYTES], EndpointError> {
    let mut binding = [0u8; BINDING_BYTES];
    connection
        .export_keying_material(&mut binding, BINDING_LABEL, BINDING_CONTEXT)
        .map_err(|error| EndpointError::Exporter(format!("{error:?}")))?;
    Ok(binding)
}

#[cfg(test)]
mod tests;
