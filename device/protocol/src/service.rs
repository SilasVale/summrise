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

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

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

/// A validated service name.
///
/// Construct one with [`ServiceName::parse`] (or `TryFrom`); the inner string is never handed out
/// mutably, so the invariants above hold for the whole lifetime of the value.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServiceName(String);

/// Why a string is not a service name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceNameError {
    /// The name has no characters.
    Empty,
    /// The name is longer than [`MAX_SERVICE_NAME_LEN`] bytes.
    TooLong {
        /// The rejected length, in bytes.
        len: usize,
    },
    /// A character outside `[a-z0-9.-]`.
    InvalidChar {
        /// The byte offset of the character.
        index: usize,
        /// The rejected character.
        ch: char,
    },
    /// One dot-separated segment is empty (a leading, trailing or doubled dot).
    EmptySegment {
        /// The 0-based index of the empty segment.
        index: usize,
    },
}

impl ServiceName {
    /// Parse and validate a service name.
    pub fn parse(value: &str) -> Result<ServiceName, ServiceNameError> {
        if value.is_empty() {
            return Err(ServiceNameError::Empty);
        }
        if value.len() > MAX_SERVICE_NAME_LEN {
            return Err(ServiceNameError::TooLong { len: value.len() });
        }
        for (index, ch) in value.char_indices() {
            if !(ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '.') {
                return Err(ServiceNameError::InvalidChar { index, ch });
            }
        }
        for (index, segment) in value.split('.').enumerate() {
            if segment.is_empty() {
                return Err(ServiceNameError::EmptySegment { index });
            }
        }
        Ok(ServiceName(value.to_owned()))
    }

    /// The name as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The services a device offers, announced on its channel when it connects.
///
/// **ADDITIVE AND OPTIONAL, SO BOTH SIDES STAY COMPATIBLE.** An older device sends no registration
/// at all, and an older console ignores a member of the status frame it does not know. `v` is the
/// shape's version: a reader that does not know it ignores the whole registration rather than
/// reading today's members into a shape whose meaning may have changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceRegistration {
    /// The shape's version; [`SERVICE_REGISTRATION_VERSION`] is the one this build writes.
    #[serde(default)]
    pub v: u8,
    /// The names this device offers; at most [`MAX_SERVICES_PER_REGISTRATION`] on the wire.
    #[serde(default, deserialize_with = "bounded_names")]
    pub names: Vec<ServiceName>,
}

impl ServiceRegistration {
    /// The registration this build sends for `names`.
    pub fn new(names: Vec<ServiceName>) -> Self {
        Self {
            v: SERVICE_REGISTRATION_VERSION,
            names,
        }
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == SERVICE_REGISTRATION_VERSION
    }
}

/// [`ServiceRegistration::names`] on the wire: validated per name by [`ServiceName`], and bounded
/// as a list so one frame cannot make the reader hold more than the directory could ever store.
fn bounded_names<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<ServiceName>, D::Error> {
    let names = Vec::<ServiceName>::deserialize(deserializer)?;
    if names.len() > MAX_SERVICES_PER_REGISTRATION {
        return Err(serde::de::Error::custom(format!(
            "a service registration carries at most {MAX_SERVICES_PER_REGISTRATION} names, \
             this one carries {}",
            names.len()
        )));
    }
    Ok(names)
}

impl fmt::Display for ServiceName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ServiceName {
    type Err = ServiceNameError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        ServiceName::parse(value)
    }
}

impl TryFrom<&str> for ServiceName {
    type Error = ServiceNameError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        ServiceName::parse(value)
    }
}

impl TryFrom<String> for ServiceName {
    type Error = ServiceNameError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        ServiceName::parse(&value)?;
        Ok(ServiceName(value))
    }
}

impl Serialize for ServiceName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ServiceName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        ServiceName::try_from(value).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for ServiceNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServiceNameError::Empty => f.write_str("a service name is not empty"),
            ServiceNameError::TooLong { len } => write!(
                f,
                "a service name is at most {MAX_SERVICE_NAME_LEN} bytes, this one is {len}"
            ),
            ServiceNameError::InvalidChar { index, ch } => write!(
                f,
                "{ch:?} at byte {index} is not allowed; use lowercase letters, digits, '-' or '.'"
            ),
            ServiceNameError::EmptySegment { index } => {
                write!(f, "segment {index} of the service name is empty")
            }
        }
    }
}

impl std::error::Error for ServiceNameError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(value: &str) -> Result<ServiceName, ServiceNameError> {
        ServiceName::parse(value)
    }

    #[test]
    fn accepts_a_plain_lowercase_label() {
        assert_eq!(parse("terminal").expect("valid").as_str(), "terminal");
    }

    #[test]
    fn accepts_digits_dashes_and_dots() {
        assert_eq!(
            parse("gpu-0.node.1").expect("valid").as_str(),
            "gpu-0.node.1"
        );
    }

    #[test]
    fn accepts_the_maximum_length() {
        let longest = "a".repeat(MAX_SERVICE_NAME_LEN);
        assert_eq!(
            parse(&longest)
                .expect("64 bytes is the limit, inclusive")
                .as_str(),
            longest
        );
    }

    #[test]
    fn rejects_empty() {
        assert_eq!(parse(""), Err(ServiceNameError::Empty));
    }

    #[test]
    fn rejects_one_byte_too_long() {
        let too_long = "a".repeat(MAX_SERVICE_NAME_LEN + 1);
        assert_eq!(
            parse(&too_long),
            Err(ServiceNameError::TooLong {
                len: MAX_SERVICE_NAME_LEN + 1
            })
        );
    }

    #[test]
    fn rejects_uppercase() {
        assert_eq!(
            parse("Terminal"),
            Err(ServiceNameError::InvalidChar { index: 0, ch: 'T' })
        );
    }

    #[test]
    fn rejects_a_slash() {
        assert_eq!(
            parse("abc/def"),
            Err(ServiceNameError::InvalidChar { index: 3, ch: '/' })
        );
    }

    #[test]
    fn rejects_other_separators_and_spaces() {
        assert!(matches!(
            parse("a_b"),
            Err(ServiceNameError::InvalidChar { index: 1, ch: '_' })
        ));
        assert!(matches!(
            parse("a b"),
            Err(ServiceNameError::InvalidChar { index: 1, ch: ' ' })
        ));
    }

    #[test]
    fn rejects_dot_dot_traversal() {
        assert!(matches!(
            parse(".."),
            Err(ServiceNameError::EmptySegment { .. })
        ));
        assert_eq!(
            parse("a..b"),
            Err(ServiceNameError::EmptySegment { index: 1 })
        );
        assert!(matches!(
            parse("../etc"),
            Err(ServiceNameError::InvalidChar { index: 2, ch: '/' })
        ));
    }

    #[test]
    fn rejects_leading_and_trailing_dots() {
        assert_eq!(
            parse(".terminal"),
            Err(ServiceNameError::EmptySegment { index: 0 })
        );
        assert_eq!(
            parse("terminal."),
            Err(ServiceNameError::EmptySegment { index: 1 })
        );
    }

    #[test]
    fn display_round_trips_the_input() {
        assert_eq!(
            parse("gpu-0.node").expect("valid").to_string(),
            "gpu-0.node"
        );
    }

    #[test]
    fn serde_is_the_bare_string() {
        let name = parse("terminal").expect("valid");
        assert_eq!(
            serde_json::to_string(&name).expect("serializes"),
            "\"terminal\""
        );
        assert_eq!(
            serde_json::from_str::<ServiceName>("\"terminal\"").expect("deserializes"),
            name
        );
    }

    #[test]
    fn deserialization_reapplies_the_rules() {
        assert!(serde_json::from_str::<ServiceName>("\"Terminal\"").is_err());
        assert!(serde_json::from_str::<ServiceName>("\"\"").is_err());
        assert!(serde_json::from_str::<ServiceName>("\"a..b\"").is_err());
    }

    #[test]
    fn try_from_string_validates() {
        assert!(ServiceName::try_from("terminal".to_owned()).is_ok());
        assert!(ServiceName::try_from("Nope".to_owned()).is_err());
        assert!(ServiceName::from_str("terminal").is_ok());
    }

    #[test]
    fn error_messages_name_the_problem() {
        assert!(ServiceNameError::Empty.to_string().contains("not empty"));
        assert!(ServiceNameError::TooLong { len: 65 }
            .to_string()
            .contains("65"));
        assert!(ServiceNameError::EmptySegment { index: 1 }
            .to_string()
            .contains('1'));
    }

    #[test]
    fn registration_is_a_versioned_bounded_list_of_names() {
        let registration = ServiceRegistration::new(vec![
            parse("browser").expect("valid"),
            parse("files").expect("valid"),
        ]);
        let value = serde_json::to_value(&registration).expect("serializes");
        assert_eq!(
            value,
            serde_json::json!({ "v": SERVICE_REGISTRATION_VERSION, "names": ["browser", "files"] })
        );
        assert_eq!(
            serde_json::from_value::<ServiceRegistration>(value).expect("deserializes"),
            registration
        );
        assert!(registration.understood());
    }

    #[test]
    fn registration_revalidates_every_name_on_read() {
        assert!(serde_json::from_value::<ServiceRegistration>(
            serde_json::json!({ "v": 1, "names": ["Terminal"] })
        )
        .is_err());
        assert!(serde_json::from_value::<ServiceRegistration>(
            serde_json::json!({ "v": 1, "names": ["a..b"] })
        )
        .is_err());
    }

    #[test]
    fn registration_refuses_more_names_than_the_cap() {
        let names: Vec<String> = (0..=MAX_SERVICES_PER_REGISTRATION)
            .map(|index| format!("svc-{index:02}"))
            .collect();
        assert!(serde_json::from_value::<ServiceRegistration>(
            serde_json::json!({ "v": 1, "names": names })
        )
        .is_err());

        let full: Vec<String> = (0..MAX_SERVICES_PER_REGISTRATION)
            .map(|index| format!("svc-{index:02}"))
            .collect();
        let read = serde_json::from_value::<ServiceRegistration>(
            serde_json::json!({ "v": 1, "names": full }),
        )
        .expect("exactly the cap fits");
        assert_eq!(read.names.len(), MAX_SERVICES_PER_REGISTRATION);
    }

    #[test]
    fn registration_without_names_reads_as_empty() {
        let read = serde_json::from_value::<ServiceRegistration>(serde_json::json!({ "v": 1 }))
            .expect("the list is optional");
        assert!(read.names.is_empty());
    }

    #[test]
    fn an_unknown_version_is_not_understood() {
        let read = serde_json::from_value::<ServiceRegistration>(
            serde_json::json!({ "v": SERVICE_REGISTRATION_VERSION + 1, "names": ["terminal"] }),
        )
        .expect("a newer shape still parses");
        assert!(!read.understood());
    }
}
