//! The TLS configuration both ends of the mesh handshake use.
//!
//! The client configuration pins the server and presents no certificate; the
//! server configuration presents ours and leaves the client's identity to the
//! signed hello. All of it is TLS 1.3 with the `ring` provider, explicitly.

use std::sync::Arc;

use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use crate::cert;
use crate::hello::PublicKey;
use crate::keys::{pkcs8_ed25519, Identity};

use super::{EndpointError, PinnedServerVerifier, ALPN};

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
