//! The server challenge: fresh bytes from the OS CSPRNG, and the frame reading of it.
//!
//! Split from `hello.rs` (third cut). `super::*` brings the parent imports.

use super::*;

/// The first frame a server sends on a connection: `{bytes}`.
///
/// The bytes are fresh for the connection and unpredictable. The dialer must
/// echo them in its [`Hello`] and sign them; the server compares the echo with
/// the value it issued on this connection before it looks at the signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Challenge {
    /// The challenge bytes, from the OS CSPRNG.
    pub bytes: [u8; CHALLENGE_BYTES],
}

impl Challenge {
    /// Draw a challenge from the OS CSPRNG.
    pub fn generate() -> Self {
        let mut bytes = [0u8; CHALLENGE_BYTES];
        OsRng.fill_bytes(&mut bytes);
        Self { bytes }
    }

    /// A challenge with caller-supplied bytes, for a test that needs them
    /// fixed. Production callers use [`Challenge::generate`].
    pub fn from_bytes(bytes: [u8; CHALLENGE_BYTES]) -> Self {
        Self { bytes }
    }

    /// Does this challenge echo `other`?
    ///
    /// The comparison does not stop at the first differing byte: a challenge
    /// is public, but a timing side channel here would still tell a dialer how
    /// much of a guessed value was right.
    pub fn matches(&self, other: &Self) -> bool {
        let mut difference = 0u8;
        for (received, expected) in self.bytes.iter().zip(other.bytes.iter()) {
            difference |= received ^ expected;
        }
        difference == 0
    }

    /// Wrap this challenge in the frame that carries it.
    pub fn to_frame(&self) -> Result<Frame, HelloError> {
        let payload =
            serde_json::to_value(self).map_err(|error| HelloError::Malformed(error.to_string()))?;
        Ok(Frame {
            kind: Kind::Challenge,
            // A challenge is not a request and has no request id.
            id: 0,
            payload,
        })
    }

    /// Read a challenge from a frame, refusing any other kind.
    pub fn from_frame(frame: &Frame) -> Result<Self, HelloError> {
        if frame.kind != Kind::Challenge {
            return Err(HelloError::NotChallenge);
        }
        serde_json::from_value(frame.payload.clone())
            .map_err(|error| HelloError::Malformed(error.to_string()))
    }
}
