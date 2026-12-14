//! The wire vocabulary every shape in this module shares: the version numbers and limits, the
//! one refusal type, and the member readers that enforce them.
//!
//! Split from `principal.rs` (fifth cut). `super::*` brings the parent imports.

use super::*;

/// The one assertion shape this build writes.
pub const ASSERTION_VERSION: u8 = 1;

/// The one holder-proof shape this build writes.
pub const PROOF_VERSION: u8 = 1;

/// The longest lifetime an assertion may claim: one hour.
///
/// The device re-checks it on read, so a clock or a buggy mint cannot stretch a credential past
/// this. Revocation lag is bounded by it, while an offline device still works inside it.
pub const MAX_ASSERTION_TTL_MS: u64 = 60 * 60 * 1000;

/// The most services one assertion may narrow a principal to.
pub const MAX_SERVICES: usize = 128;

/// The most bytes one principal credential may occupy on the wire.
pub const MAX_CREDENTIAL_BYTES: usize = 8192;

/// Why a principal value was refused.
///
/// The set is closed and every variant is fieldless: no error carries an id, a workspace, a
/// role, a service or a signature back to a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrincipalWireError {
    /// A version was present but is not the one shape this build knows.
    UnsupportedVersion,
    /// A member is missing, mistyped, out of bounds, or not the exact lowercase hex/id shape.
    Malformed,
    /// A signature member is not exactly 128 lowercase hex characters.
    BadSignature,
}

impl fmt::Display for PrincipalWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            PrincipalWireError::UnsupportedVersion => "unsupported principal version",
            PrincipalWireError::Malformed => "malformed principal value",
            PrincipalWireError::BadSignature => "malformed principal signature",
        };
        f.write_str(message)
    }
}

impl std::error::Error for PrincipalWireError {}

/// Exactly `len` ASCII characters from `[0-9a-f]`. Uppercase and short forms are both refused.
pub(crate) fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

pub(crate) fn hex_member(
    object: &Map<String, Value>,
    name: &str,
    len: usize,
) -> Result<String, PrincipalWireError> {
    match object.get(name) {
        Some(Value::String(text)) if is_lower_hex(text, len) => Ok(text.clone()),
        _ => Err(PrincipalWireError::Malformed),
    }
}

pub(crate) fn u64_member(
    object: &Map<String, Value>,
    name: &str,
) -> Result<u64, PrincipalWireError> {
    match object.get(name) {
        Some(Value::Number(number)) => number.as_u64().ok_or(PrincipalWireError::Malformed),
        _ => Err(PrincipalWireError::Malformed),
    }
}

/// Read the `v` member of a versioned body.
///
/// A missing member is an unsupported version, not the legacy shape: these members only exist
/// inside a shape that is already versioned. A mistyped one is malformed; a well-typed but
/// different number is an unsupported version.
pub(crate) fn version(object: &Map<String, Value>, expected: u8) -> Result<u8, PrincipalWireError> {
    match object.get("v") {
        Some(Value::Number(number)) => match number.as_u64() {
            Some(v) if v == u64::from(expected) => Ok(expected),
            _ => Err(PrincipalWireError::UnsupportedVersion),
        },
        None => Err(PrincipalWireError::UnsupportedVersion),
        _ => Err(PrincipalWireError::Malformed),
    }
}
