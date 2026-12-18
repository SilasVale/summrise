//! The TLS configuration both ends of the mesh handshake use.
//!
//! The client configuration pins the server and presents no certificate; the
//! server configuration presents ours and leaves the client's identity to the
//! signed hello. All of it is TLS 1.3 with the `ring` provider, explicitly.

use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use crate::cert;
use crate::hello::PublicKey;
use crate::keys::{pkcs8_ed25519, Identity};

use super::{EndpointError, PinnedServerVerifier, ALPN};

/// How long one mesh QUIC connection may sit without traffic before it is closed as idle.
///
/// quinn's default transport is a 30 s idle timeout with no keep-alive. A long target tool call
/// (`runs.exec` may run up to 600 s) sends no frame on the channel while the target executes, so
/// the connection idled out and the caller's `recv_frame` failed with a session error about 30 s
/// in — surfacing as a gateway 502 while the tool kept running (the 2.2.0 canary 43.2 s run / 502
/// at 31.4 s). The O10 deadline hierarchy lets a `runs.*` call return at 625 s (630 s gateway),
/// so the idle bound outlasts that with margin. Liveness is kept by the keep-alive below; a dead
/// peer is still detected by QUIC loss detection, not by this timer.
pub const MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(900);

/// The keep-alive PING interval on a mesh QUIC connection.
///
/// Sending a PING every 10 s resets both peers' idle timers while a tool runs or a stream sits
/// quiet, without any application-level frame. The mesh handshake and all frame formats stay
/// unchanged.
pub const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(10);

/// The transport configuration every mesh QUIC endpoint uses.
fn transport_config() -> Arc<quinn::TransportConfig> {
    transport_config_with(MAX_IDLE_TIMEOUT, Some(KEEP_ALIVE_INTERVAL))
}

/// [`transport_config`] with explicit values, so a test can shrink the idle bound and prove the
/// keep-alive is what keeps a long quiet call alive.
fn transport_config_with(
    idle: Duration,
    keep_alive: Option<Duration>,
) -> Arc<quinn::TransportConfig> {
    let mut transport = quinn::TransportConfig::default();
    let idle =
        quinn::IdleTimeout::try_from(idle).expect("a QUIC idle timeout within the varint bound");
    transport.max_idle_timeout(Some(idle));
    transport.keep_alive_interval(keep_alive);
    Arc::new(transport)
}

/// The crypto provider: `ring`, explicitly, so the build never falls through
/// to a platform verifier or a second crypto stack.
pub(super) fn provider() -> Arc<rustls::crypto::CryptoProvider> {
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
    client_config_with(pinned, transport_config())
}

/// [`client_config`] with an explicit transport configuration.
fn client_config_with(
    pinned: Option<PublicKey>,
    transport: Arc<quinn::TransportConfig>,
) -> Result<quinn::ClientConfig, EndpointError> {
    let crypto = rustls_client_config(pinned)?;
    let quic = quinn::crypto::rustls::QuicClientConfig::try_from(crypto)
        .map_err(|error| EndpointError::Config(format!("QUIC refuses the TLS config: {error}")))?;
    let mut config = quinn::ClientConfig::new(Arc::new(quic));
    config.transport_config(transport);
    Ok(config)
}

/// The quinn server configuration, derived from [`rustls_server_config`].
pub fn server_config(identity: &Identity) -> Result<quinn::ServerConfig, EndpointError> {
    server_config_with(identity, transport_config())
}

/// [`server_config`] with an explicit transport configuration.
fn server_config_with(
    identity: &Identity,
    transport: Arc<quinn::TransportConfig>,
) -> Result<quinn::ServerConfig, EndpointError> {
    let crypto = rustls_server_config(identity)?;
    let quic = quinn::crypto::rustls::QuicServerConfig::try_from(crypto)
        .map_err(|error| EndpointError::Config(format!("QUIC refuses the TLS config: {error}")))?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(quic));
    config.transport_config(transport);
    Ok(config)
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::keys::Identity;

    /// A 350 ms idle bound with an optional 50 ms keep-alive, and a 900 ms silent gap in the middle
    /// of one request/answer pair. The production bounds are the same mechanism at 30 s/10 s; this
    /// is the cheap regression for the 43 s `runs.exec` / 31.4 s 502 canary failure.
    async fn quiet_round_trip(keep_alive: Option<Duration>) -> Result<(), String> {
        let identity = Identity::generate();
        let pin = identity.public_bytes();
        let transport = transport_config_with(Duration::from_millis(350), keep_alive);
        let server = quinn::Endpoint::server(
            server_config_with(&identity, Arc::clone(&transport)).map_err(|e| e.to_string())?,
            "127.0.0.1:0"
                .parse::<SocketAddr>()
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let client = quinn::Endpoint::client(
            "127.0.0.1:0"
                .parse::<SocketAddr>()
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let addr = server.local_addr().map_err(|e| e.to_string())?;
        let accept = tokio::spawn({
            let server = server.clone();
            async move {
                let incoming = server.accept().await.ok_or("no incoming")?;
                let connection = incoming.await.map_err(|e| e.to_string())?;
                let (mut send, mut recv) =
                    connection.accept_bi().await.map_err(|e| e.to_string())?;
                let mut request = [0u8; 4];
                recv.read_exact(&mut request)
                    .await
                    .map_err(|e| format!("server read: {e}"))?;
                // The target is "executing a long tool": no frame in either direction for 900 ms,
                // which is well past the 350 ms idle bound.
                tokio::time::sleep(Duration::from_millis(900)).await;
                send.write_all(b"pong").await.map_err(|e| e.to_string())?;
                send.finish().map_err(|e| e.to_string())?;
                // Keep the connection handle alive until the caller has read the answer; dropping
                // it closes the connection and can race the already-buffered reply.
                tokio::time::sleep(Duration::from_millis(400)).await;
                Ok::<(), String>(())
            }
        });
        let config = client_config_with(Some(pin), transport).map_err(|e| e.to_string())?;
        let connecting = client
            .connect_with(config, addr, "summrise-mesh")
            .map_err(|e| e.to_string())?;
        let connection = connecting
            .await
            .map_err(|e| format!("client connect: {e}"))?;
        let (mut send, mut recv) = connection.open_bi().await.map_err(|e| e.to_string())?;
        send.write_all(b"ping").await.map_err(|e| e.to_string())?;
        send.finish().map_err(|e| e.to_string())?;
        let mut answer = [0u8; 4];
        let started = std::time::Instant::now();
        match tokio::time::timeout(Duration::from_secs(3), recv.read_exact(&mut answer)).await {
            Ok(Ok(_)) => accept
                .await
                .map_err(|e| format!("server task: {e}"))?
                .map(|_| ()),
            Ok(Err(error)) => Err(format!(
                "client read after {:?}: {error}",
                started.elapsed()
            )),
            Err(_) => Err("client read: timed out waiting for the answer".to_owned()),
        }
    }

    #[tokio::test]
    async fn the_keep_alive_holds_a_quiet_channel_across_the_old_thirty_second_idle() {
        quiet_round_trip(Some(Duration::from_millis(50)))
            .await
            .expect("a quiet call stays alive with keep-alive");
    }

    #[tokio::test]
    async fn without_keep_alive_the_default_idle_timeout_closes_a_quiet_channel() {
        // The same scaled window with the old quinn default (no keep-alive) fails: that is the
        // 2.2.0 canary's ~30 s idle close on a 43 s runs.exec, reproduced at 1/86 scale.
        let error = quiet_round_trip(None)
            .await
            .expect_err("without keep-alive the idle bound closes the channel");
        assert!(
            error.contains("client read") || error.contains("client connect"),
            "the close is observed by the caller: {error}"
        );
    }

    #[test]
    fn the_production_transport_outlasts_the_longest_mcp_deadline() {
        assert!(
            MAX_IDLE_TIMEOUT >= Duration::from_secs(630),
            "the idle bound outlasts the 630 s runs.* gateway deadline"
        );
        assert!(
            KEEP_ALIVE_INTERVAL < MAX_IDLE_TIMEOUT / 2,
            "several keep-alives fit inside the idle bound"
        );
    }
}
