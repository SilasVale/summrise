//! The versioned service reference: a scheme and a validated name.

use serde::{Deserialize, Serialize};

use super::{ServiceName, UriScheme, SERVICE_REF_VERSION};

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
