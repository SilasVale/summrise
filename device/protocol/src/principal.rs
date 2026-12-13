//! PrincipalAssertion v1 and HolderProof v1: the inert wire shapes of a portable principal
//! identity, and the canonical-JSON helper both ends of a holder proof agree on.
//!
//! This is a wire type only - nothing calls it in this slice. The console mints an assertion, the
//! client signs a proof with a holder key it keeps, and the device verifies both in later slices;
//! the one `summrise_core::auth::authorize` call at the target stays the only authorization
//! decision. An assertion is an identity and workspace-membership fact, never a second policy.
//!
//! Three rules hold for every reader here:
//!
//! * **An unknown `v` is refused whole.** A reader never partially decodes a shape it does not
//!   know, and inside a present principal member an absent `v` is not the legacy shape - the
//!   member itself is new, so it is an unsupported version, not a value to guess at.
//! * **Serde is not the check.** Every field is re-validated on read: ids are exactly the
//!   lowercase hex length the design names, services are parsed [`ServiceName`]s with no
//!   duplicates, and the lifetime is re-checked against [`MAX_ASSERTION_TTL_MS`].
//! * **One authority credential per frame.** A value carrying an assertion together with a grant
//!   or a token is `Malformed`; dual-read is either shape or the other, never both.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::service::ServiceName;
use crate::{GrantEnvelope, TokenScope};

mod assertion;

pub use assertion::*;

mod proof;

pub use proof::*;

mod credential;

pub use credential::*;

mod actor;

pub use actor::*;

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
fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn hex_member(
    object: &Map<String, Value>,
    name: &str,
    len: usize,
) -> Result<String, PrincipalWireError> {
    match object.get(name) {
        Some(Value::String(text)) if is_lower_hex(text, len) => Ok(text.clone()),
        _ => Err(PrincipalWireError::Malformed),
    }
}

fn u64_member(object: &Map<String, Value>, name: &str) -> Result<u64, PrincipalWireError> {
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
fn version(object: &Map<String, Value>, expected: u8) -> Result<u8, PrincipalWireError> {
    match object.get("v") {
        Some(Value::Number(number)) => match number.as_u64() {
            Some(v) if v == u64::from(expected) => Ok(expected),
            _ => Err(PrincipalWireError::UnsupportedVersion),
        },
        None => Err(PrincipalWireError::UnsupportedVersion),
        _ => Err(PrincipalWireError::Malformed),
    }
}

/// The canonical JSON both ends of a holder proof hash: object keys sorted, no whitespace.
///
/// Two writers must agree on the bytes or every proof fails verification, so the rule is stated
/// here rather than left to a serializer's defaults:
///
/// * object members are ordered by key, compared as UTF-8 bytes (ASCII keys, the only ones this
///   wire has, compare identically in JavaScript);
/// * arrays keep their order - they are data, not sets;
/// * no whitespace is written;
/// * scalars use serde_json's spelling. Integers are exact; a proof should carry no floats,
///   because JSON has no single spelling for them across languages.
pub fn canonical_json(value: Value) -> String {
    sorted(value).to_string()
}

fn sorted(value: Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut keys: Vec<String> = object.keys().cloned().collect();
            keys.sort();
            let mut ordered = Map::new();
            for key in keys {
                let member = object.get(&key).cloned().expect("a key from this object");
                ordered.insert(key, sorted(member));
            }
            Value::Object(ordered)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        scalar => scalar,
    }
}
