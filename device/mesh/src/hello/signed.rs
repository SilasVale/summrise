//! The signed hello: the first frame a dialer sends after the challenge, and the signing and
//! reading of it.
//!
//! Split from `hello.rs` (second cut). `super::*` brings the parent imports.

use super::*;

/// The first frame a dialer sends after the challenge: `{peer_id_hex,
/// challenge, sig}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    /// The name the control plane knows this peer by, hex for a mesh peer.
    pub peer_id_hex: String,
    /// The connection's challenge, echoed byte for byte.
    pub challenge: [u8; CHALLENGE_BYTES],
    /// The TLS session's exporter value. **THIS IS WHAT BINDS THE SIGNATURE TO THE CONNECTION.** Without
    /// it a malicious peer that is the dialer's TLS server can relay a third peer's live challenge and
    /// forward the resulting hello to that peer: the challenge is fresh per connection, but the signature
    /// never named the connection it was made on.
    pub binding: [u8; BINDING_BYTES],
    /// Hex Ed25519 signature over [`Hello::signed_message`].
    pub sig: String,
}

impl Hello {
    /// Sign a hello for `peer_id` over the connection's `challenge`.
    pub fn sign(
        identity: &Identity,
        peer_id: impl Into<String>,
        challenge: &Challenge,
        binding: &[u8; BINDING_BYTES],
    ) -> Self {
        let peer_id = peer_id.into();
        let signature = identity.sign(&Self::signed_message(&peer_id, challenge, binding));
        Self {
            peer_id_hex: peer_id,
            challenge: challenge.bytes,
            binding: *binding,
            sig: hex_encode(&signature),
        }
    }

    /// The exact bytes the signature covers:
    /// `hello\n{peer_id_hex}\n{challenge_hex}\n{binding_hex}`, lowercase hex.
    ///
    /// **THE BINDING LINE IS THE REFLECTION DEFENCE.** It names a value only the two ends of one TLS
    /// session can derive, so a hello made on one connection does not verify on another.
    pub fn signed_message(
        peer_id: &str,
        challenge: &Challenge,
        binding: &[u8; BINDING_BYTES],
    ) -> Vec<u8> {
        format!(
            "hello\n{peer_id}\n{}\n{}",
            hex_encode(&challenge.bytes),
            hex_encode(binding)
        )
        .into_bytes()
    }

    /// Verify this hello for the pin the resolver produced on the challenge
    /// this connection issued.
    ///
    /// The echo is checked first, in constant time, so a replayed hello is
    /// refused before the signature is even considered.
    pub fn verify(
        &self,
        public: &PublicKey,
        challenge: &Challenge,
        binding: &[u8; BINDING_BYTES],
    ) -> Result<(), HelloError> {
        if !challenge.matches(&Challenge::from_bytes(self.challenge)) {
            return Err(HelloError::ChallengeMismatch);
        }
        // THE BINDING, BEFORE THE SIGNATURE, IN CONSTANT TIME. A hello lifted from another connection is
        // refused here even when its signature is perfectly valid — which is the whole point: the
        // signature alone never named the channel it was made on.
        let mut difference = 0u8;
        for (received, expected) in self.binding.iter().zip(binding.iter()) {
            difference |= received ^ expected;
        }
        if difference != 0 {
            return Err(HelloError::BindingMismatch);
        }

        let raw = hex_decode(&self.sig).map_err(|error| {
            HelloError::Malformed(format!("the hello signature is not hex: {error}"))
        })?;
        let signature: [u8; SIGNATURE_BYTES] = raw.try_into().map_err(|raw: Vec<u8>| {
            HelloError::Malformed(format!(
                "an Ed25519 signature is {SIGNATURE_BYTES} bytes; this one is {}",
                raw.len()
            ))
        })?;
        // The signature is over the challenge this connection issued, not the
        // one the hello happens to carry: the echo above already proved them
        // equal, and this keeps the verified message tied to the server's
        // fresh value.
        verify_signature(
            public,
            &Self::signed_message(&self.peer_id_hex, challenge, binding),
            &signature,
        )
        .map_err(|error| match error {
            KeyError::InvalidPublicKey => {
                HelloError::Malformed("the resolved pin is not an Ed25519 public key".into())
            }
            _ => HelloError::BadSignature,
        })
    }

    /// Wrap this hello in the frame that carries it.
    pub fn to_frame(&self) -> Result<Frame, HelloError> {
        let payload =
            serde_json::to_value(self).map_err(|error| HelloError::Malformed(error.to_string()))?;
        Ok(Frame {
            kind: Kind::Hello,
            // A hello is not a request and has no request id.
            id: 0,
            payload,
        })
    }

    /// Read a hello from a frame, refusing any other kind.
    pub fn from_frame(frame: &Frame) -> Result<Self, HelloError> {
        if frame.kind != Kind::Hello {
            return Err(HelloError::NotFirstFrame);
        }
        serde_json::from_value(frame.payload.clone())
            .map_err(|error| HelloError::Malformed(error.to_string()))
    }
}
