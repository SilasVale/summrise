//! Why a challenge or a hello was refused, and how each refusal reads.
//!
//! Split from `hello.rs` (first cut). `super::*` brings the parent imports.

/// Why a challenge or a hello was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelloError {
    /// The resolver has no pin for this peer id.
    UnknownPeer(String),
    /// The signature does not verify for the resolved pin.
    BadSignature,
    /// The hello does not echo the challenge issued on this connection.
    ChallengeMismatch,
    /// The hello was signed over a different TLS connection's exporter.
    BindingMismatch,
    /// The payload is not a hello (bad hex, wrong length, wrong JSON).
    Malformed(String),
    /// The first frame was not a hello.
    NotFirstFrame,
    /// The server's first frame was not a challenge.
    NotChallenge,
}

impl std::fmt::Display for HelloError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownPeer(peer_id) => write!(f, "no mesh pin is known for peer {peer_id:?}"),
            Self::BadSignature => f.write_str("the mesh hello signature does not verify"),
            Self::ChallengeMismatch => {
                f.write_str("the mesh hello does not echo this connection's challenge")
            }
            Self::BindingMismatch => {
                f.write_str("the mesh hello is bound to a different TLS connection")
            }
            Self::Malformed(message) => write!(f, "not a mesh hello: {message}"),
            Self::NotFirstFrame => {
                f.write_str("the first mesh frame from a client must be a hello")
            }
            Self::NotChallenge => {
                f.write_str("the first mesh frame from a server must be a challenge")
            }
        }
    }
}

impl std::error::Error for HelloError {}
