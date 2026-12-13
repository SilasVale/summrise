//! The pinned server-certificate verifier.
//!
//! The pin is enforced on the certificate rustls actually received, against
//! every key the client trusts - the one place where a wrong address becomes a
//! failed handshake instead of a connection to the wrong machine. A mismatch
//! carries [`PinMismatchError`] so a caller can tell it from any other TLS
//! failure with [`is_pin_mismatch`].

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, SignatureScheme};

use crate::cert;
use crate::hello::PublicKey;
use crate::keys::{hex_encode, PUBLIC_KEY_BYTES};

use super::tls::provider;
use super::EndpointError;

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
