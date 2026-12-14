//! The relay TLS error vocabulary.
//!
//! A pure move from `relay_tls.rs`: [`RelayTlsError`] is the one error type the
//! session and the bridge report, and it is re-exported by the parent module
//! (and from `lib.rs`), so its path is unchanged.

use crate::frame::FrameError;
use crate::hello::HelloError;

/// Why a relayed TLS session could not be built or used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayTlsError {
    /// No peer key was supplied. There is no accept-any verifier here.
    MissingPin,
    /// A rustls configuration could not be built from the identity.
    Config(String),
    /// The TLS handshake failed — including a pin mismatch, and including a
    /// transport error during the handshake.
    Handshake(String),
    /// A frame could not be read or written over the TLS stream.
    Frame(FrameError),
    /// The client's hello was not acceptable.
    Hello(HelloError),
    /// Both sides of `for_peer` named the same key; there is no lower key.
    SamePeer,
    /// The TLS exporter that binds a hello to its connection could not be derived.
    Exporter(String),
}

impl std::fmt::Display for RelayTlsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingPin => f.write_str("a peer pin is required; refusing to accept any key"),
            Self::Config(message) => {
                write!(f, "the relay TLS configuration is unusable: {message}")
            }
            Self::Handshake(message) => write!(f, "the relay TLS handshake failed: {message}"),
            Self::Frame(error) => write!(f, "{error}"),
            Self::Hello(error) => write!(f, "{error}"),
            Self::SamePeer => {
                f.write_str("for_peer needs two different mesh identities, not one key twice")
            }
            Self::Exporter(message) => write!(f, "the relay TLS binding failed: {message}"),
        }
    }
}

impl std::error::Error for RelayTlsError {}

impl From<FrameError> for RelayTlsError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

impl From<HelloError> for RelayTlsError {
    fn from(error: HelloError) -> Self {
        Self::Hello(error)
    }
}
