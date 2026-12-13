//! Service names: the bounded label a device registers with the console's service directory.
//!
//! A service name is one DNS-like name: lowercase ASCII letters, digits, `-` and `.`, at most
//! [`MAX_SERVICE_NAME_LEN`] bytes. `.` separates segments and no segment may be empty, so a name can
//! never carry `..`, a leading dot or a trailing dot - a directory keys and joins by these names,
//! and a traversal-shaped one is the input that must never reach it.
//!
//! The type is the validation: the only ways in are [`ServiceName::parse`] and the `TryFrom` impls,
//! so every `ServiceName` in the process is already bounded and character-checked, and serde
//! deserialization re-applies the same rules instead of trusting the wire.

use serde::{Deserialize, Serialize};

mod service_name;
mod service_registration;
mod service_uri;
mod uri_scheme;

pub use service_name::*;
pub use service_registration::*;
pub use service_uri::*;
pub use uri_scheme::*;

/// The longest service name accepted, in bytes.
pub const MAX_SERVICE_NAME_LEN: usize = 64;

/// The most service names one registration carries on the wire.
///
/// The console's directory has the same per-device ceiling, so a registration this bound accepts
/// is never refused for its length alone; the bound exists so a frame cannot make the reader hold
/// an unbounded list before the directory ever sees it.
pub const MAX_SERVICES_PER_REGISTRATION: usize = 64;

/// The registration shape this build writes.
pub const SERVICE_REGISTRATION_VERSION: u8 = 1;

/// The `ServiceRef` shape this build writes.
pub const SERVICE_REF_VERSION: u8 = 1;

/// One versioned spelling of a service: `{ "v", "scheme", "name" }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceRef {
    /// The shape's version; [`SERVICE_REF_VERSION`] is the one this build writes. Required on the
    /// wire: the shape has no legacy spelling, so a missing `v` is refused, never assumed.
    pub v: u8,
    /// Which door the name belongs to.
    pub scheme: UriScheme,
    /// The validated name.
    pub name: ServiceName,
}

impl ServiceRef {
    /// The v1 ref for `scheme` and `name`.
    pub fn new(scheme: UriScheme, name: ServiceName) -> Self {
        Self {
            v: SERVICE_REF_VERSION,
            scheme,
            name,
        }
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == SERVICE_REF_VERSION
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_ref_round_trips_as_a_versioned_shape() {
        let reference = ServiceRef::new(
            UriScheme::Mcp,
            ServiceName::parse("terminal").expect("valid"),
        );
        let value = serde_json::to_value(&reference).expect("serializes");
        assert_eq!(
            value,
            serde_json::json!({ "v": SERVICE_REF_VERSION, "scheme": "mcp", "name": "terminal" })
        );
        assert_eq!(
            serde_json::from_value::<ServiceRef>(value).expect("deserializes"),
            reference
        );
        assert!(reference.understood());
    }

    #[test]
    fn service_ref_reads_an_unknown_version_without_understanding_it() {
        let read = serde_json::from_value::<ServiceRef>(serde_json::json!({
            "v": SERVICE_REF_VERSION + 1,
            "scheme": "panel",
            "name": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        }))
        .expect("a newer shape still parses");
        assert_eq!(read.v, SERVICE_REF_VERSION + 1);
        assert!(!read.understood());
        assert_eq!(read.scheme, UriScheme::Panel);
    }

    #[test]
    fn service_ref_refuses_a_missing_version() {
        // No legacy ServiceRef spelling ever existed: the shape was born versioned, and it only
        // rides inside members that are themselves new. An absent `v` is not v1.
        assert!(
            serde_json::from_value::<ServiceRef>(
                serde_json::json!({ "scheme": "mcp", "name": "terminal" })
            )
            .is_err(),
            "a ServiceRef without a version is refused, never defaulted"
        );
    }

    #[test]
    fn service_ref_revalidates_its_members_on_read() {
        assert!(serde_json::from_value::<ServiceRef>(
            serde_json::json!({ "v": 1, "scheme": "http", "name": "terminal" })
        )
        .is_err());
        assert!(serde_json::from_value::<ServiceRef>(
            serde_json::json!({ "v": 1, "scheme": "mcp", "name": "Terminal" })
        )
        .is_err());
    }
}
