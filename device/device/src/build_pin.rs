//! The build's compiled workspace root pin (`SUMMRISE_CONSOLE_GRANT_KEY`).
//!
//! The public key is embedded at build time from the environment variable; the root seed never
//! ships in a build. It is the one trust anchor every signed fact — grants, routes, revocations,
//! enrollment credentials, subkey certificates, control facts — chains to.
//!
//! S5 P4 moved this seam out of the retired `console.rs`, and C5e retired the console crate, but the
//! pin still anchors the mesh, the control role, the enrollment flow and the target admission. The
//! environment variable keeps its name (and the build pin its value): the env/on-disk naming
//! contract is kept through C5e.

use ed25519_dalek::VerifyingKey;

/// The placeholder that ships when no console grant key was configured at build time.
///
/// All-zero is not a point anybody signs with: [`parse_console_key`] refuses it by name, so a build
/// that pins no key accepts no control frame. This is the same compile-time seam as the
/// release key: a key the running service could replace at runtime would be no pin at all.
pub(crate) const PLACEHOLDER_CONSOLE_GRANT_KEY_HEX: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

/// The console grant public key, embedded at build time from `SUMMRISE_CONSOLE_GRANT_KEY`.
///
/// `option_env!` is deliberate: a build that passes no `RUSTFLAGS`/env value still compiles, with
/// the placeholder. The placeholder key is not a valid Ed25519 point, so any verification attempt
/// fails closed (and [`pinned_console_key`] returns `KeyError::Placeholder` by name).
pub(crate) const CONSOLE_GRANT_KEY_HEX: &str = match option_env!("SUMMRISE_CONSOLE_GRANT_KEY") {
    Some(value) => value,
    None => PLACEHOLDER_CONSOLE_GRANT_KEY_HEX,
};

/// Why the build's pinned key cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyError {
    /// No key was configured at build time (the all-zero placeholder ships).
    Placeholder,
    /// The configured value is not a valid 32-byte Ed25519 public key (64 hex characters).
    BadKey,
}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyError::Placeholder => write!(
                f,
                "this build pins no workspace root key: set \
                 SUMMRISE_CONSOLE_GRANT_KEY at build time to trust signed facts"
            ),
            KeyError::BadKey => write!(
                f,
                "the build's SUMMRISE_CONSOLE_GRANT_KEY is not a 32-byte Ed25519 public key \
                 (64 hex characters)"
            ),
        }
    }
}

impl std::error::Error for KeyError {}

/// Parse one configured key: `None` and the placeholder are [`KeyError::Placeholder`], a value
/// that is not 64 hex characters or not an Ed25519 point is [`KeyError::BadKey`].
pub(crate) fn parse_console_key(text: Option<&str>) -> Result<VerifyingKey, KeyError> {
    let text = text.ok_or(KeyError::Placeholder)?;
    let raw = decode_hex_32(text).ok_or(KeyError::BadKey)?;
    if raw == [0u8; 32] {
        return Err(KeyError::Placeholder);
    }
    VerifyingKey::from_bytes(&raw).map_err(|_| KeyError::BadKey)
}

fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    let digits = text.trim().as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(digits.as_chunks::<2>().0) {
        *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(out)
}

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The compile-time key, or the refusal a placeholder build ships with.
pub(crate) fn pinned_console_key() -> Result<VerifyingKey, KeyError> {
    parse_console_key(Some(CONSOLE_GRANT_KEY_HEX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_placeholder_build_pins_no_key_and_a_malformed_one_is_refused() {
        assert_eq!(
            parse_console_key(Some(PLACEHOLDER_CONSOLE_GRANT_KEY_HEX)),
            Err(KeyError::Placeholder)
        );
        assert_eq!(parse_console_key(None), Err(KeyError::Placeholder));
        assert_eq!(parse_console_key(Some("not-hex")), Err(KeyError::BadKey));
    }
}
