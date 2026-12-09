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

/// A scheme a service URI may carry in v1: the two doors of the product.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UriScheme {
    /// An MCP service name, resolved by the console's service directory.
    Mcp,
    /// A device panel, addressed by the machine's id.
    Panel,
}

impl UriScheme {
    /// The scheme as it appears on the wire (canonical lowercase).
    pub fn as_str(self) -> &'static str {
        match self {
            UriScheme::Mcp => "mcp",
            UriScheme::Panel => "panel",
        }
    }

    /// Parse one scheme, ASCII case-insensitively; the set is closed.
    pub fn parse(value: &str) -> Result<UriScheme, ServiceUriError> {
        if value.eq_ignore_ascii_case("mcp") {
            Ok(UriScheme::Mcp)
        } else if value.eq_ignore_ascii_case("panel") {
            Ok(UriScheme::Panel)
        } else {
            Err(ServiceUriError::UnknownScheme {
                scheme: value.to_owned(),
            })
        }
    }
}

/// Why a string is not a service URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceUriError {
    /// The value carries no `://`, so it is a bare name and takes the legacy path.
    NotAUri,
    /// The scheme before `://` is not one this version knows.
    UnknownScheme {
        /// The scheme as sent.
        scheme: String,
    },
    /// `://` is present but nothing follows it.
    MissingAuthority,
    /// A character reserved for a later version appears in the authority.
    ReservedPart {
        /// The first reserved character, in the order it appears.
        part: char,
    },
    /// The authority is not a service name; the inner error is the whole reason.
    Authority(ServiceNameError),
}

/// A parsed service URI: `scheme://authority`, canonicalised.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceUri {
    scheme: UriScheme,
    name: ServiceName,
    text: String,
}

impl ServiceUri {
    /// Parse a URI. A value without `://` is [`ServiceUriError::NotAUri`], never an error about names.
    pub fn parse(value: &str) -> Result<ServiceUri, ServiceUriError> {
        let (scheme, authority) = value.split_once("://").ok_or(ServiceUriError::NotAUri)?;
        let scheme = UriScheme::parse(scheme)?;
        if authority.is_empty() {
            return Err(ServiceUriError::MissingAuthority);
        }
        if let Some(part) = authority
            .chars()
            .find(|ch| matches!(ch, '/' | '?' | '#' | '@' | '%' | ':'))
        {
            return Err(ServiceUriError::ReservedPart { part });
        }
        let name = ServiceName::parse(authority).map_err(ServiceUriError::Authority)?;
        let text = format!("{}://{}", scheme.as_str(), name.as_str());
        Ok(ServiceUri { scheme, name, text })
    }

    /// The scheme the URI carries.
    pub fn scheme(&self) -> UriScheme {
        self.scheme
    }

    /// The authority: the service name (or, for `panel`, the device id spelling).
    pub fn authority(&self) -> &ServiceName {
        &self.name
    }

    /// The canonical spelling: lowercase scheme, `://`, the authority unchanged.
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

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

impl fmt::Display for UriScheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Display for ServiceUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Display for ServiceUriError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServiceUriError::NotAUri => {
                f.write_str("not a service URI: the value contains no \"://\"")
            }
            ServiceUriError::UnknownScheme { scheme } => {
                write!(f, "the scheme {scheme:?} is not one of mcp, panel")
            }
            ServiceUriError::MissingAuthority => {
                f.write_str("a service URI names an authority after \"://\"")
            }
            ServiceUriError::ReservedPart { part } => {
                write!(
                    f,
                    "{part:?} is reserved in a service URI for a later version"
                )
            }
            ServiceUriError::Authority(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ServiceUriError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ServiceUriError::Authority(error) => Some(error),
            _ => None,
        }
    }
}

impl Serialize for UriScheme {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for UriScheme {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        UriScheme::parse(&value).map_err(serde::de::Error::custom)
    }
}

impl Serialize for ServiceUri {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ServiceUri {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        ServiceUri::parse(&value).map_err(serde::de::Error::custom)
    }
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

    // ---- the service URI: the namespace's typed spelling ----

    /// A device id is 64 lowercase hex - exactly a valid `ServiceName`.
    const DEVICE_ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn uri(value: &str) -> Result<ServiceUri, ServiceUriError> {
        ServiceUri::parse(value)
    }

    fn uri_error(value: &str) -> ServiceUriError {
        uri(value).expect_err("the value is refused")
    }

    fn name(value: &str) -> ServiceName {
        ServiceName::parse(value).expect("valid")
    }

    #[test]
    fn accepts_an_mcp_uri() {
        let parsed = uri("mcp://terminal").expect("valid");
        assert_eq!(parsed.scheme(), UriScheme::Mcp);
        assert_eq!(parsed.authority(), &name("terminal"));
        assert_eq!(parsed.as_str(), "mcp://terminal");
        assert_eq!(parsed.to_string(), "mcp://terminal");
    }

    #[test]
    fn accepts_a_panel_uri() {
        let value = format!("panel://{DEVICE_ID}");
        let parsed = uri(&value).expect("valid");
        assert_eq!(parsed.scheme(), UriScheme::Panel);
        assert_eq!(parsed.authority().as_str(), DEVICE_ID);
        assert_eq!(parsed.as_str(), value);
    }

    #[test]
    fn accepts_the_longest_authority_and_no_longer() {
        let longest = "a".repeat(MAX_SERVICE_NAME_LEN);
        let parsed = uri(&format!("mcp://{longest}")).expect("64 bytes fit");
        assert_eq!(
            parsed.as_str().len(),
            "mcp://".len() + MAX_SERVICE_NAME_LEN,
            "the longest URI is 71 bytes"
        );
        assert_eq!(
            uri_error(&format!("mcp://{longest}a")),
            ServiceUriError::Authority(ServiceNameError::TooLong {
                len: MAX_SERVICE_NAME_LEN + 1
            })
        );
    }

    #[test]
    fn a_value_without_the_marker_is_not_a_uri() {
        for value in [
            "",
            "terminal",
            "gpu-0.node-1",
            "mcp:/terminal",
            "mcp//terminal",
            "http:terminal",
        ] {
            assert_eq!(uri_error(value), ServiceUriError::NotAUri, "{value:?}");
        }
    }

    #[test]
    fn rejects_an_unknown_scheme() {
        for (value, scheme) in [
            ("http://x", "http"),
            ("ftp://terminal", "ftp"),
            ("://terminal", ""),
            ("mcp+panel://x", "mcp+panel"),
        ] {
            assert_eq!(
                uri_error(value),
                ServiceUriError::UnknownScheme {
                    scheme: scheme.to_owned()
                },
                "{value:?}"
            );
        }
    }

    #[test]
    fn rejects_a_missing_authority() {
        assert_eq!(uri_error("mcp://"), ServiceUriError::MissingAuthority);
        assert_eq!(uri_error("panel://"), ServiceUriError::MissingAuthority);
    }

    #[test]
    fn rejects_every_reserved_part_before_the_name_rule() {
        for (value, part) in [
            ("mcp://x/y", '/'),
            ("mcp://x?y", '?'),
            ("mcp://x#y", '#'),
            ("mcp://x@y", '@'),
            ("mcp://x%2ey", '%'),
            ("mcp://x:y", ':'),
        ] {
            assert_eq!(
                uri_error(value),
                ServiceUriError::ReservedPart { part },
                "{value:?}"
            );
        }
        // The first reserved character of the authority is the one reported.
        assert_eq!(
            uri_error("mcp://x?y/z"),
            ServiceUriError::ReservedPart { part: '?' }
        );
        // Reserved wins over the name failure the same character would also cause.
        assert_eq!(
            uri_error("mcp:///terminal"),
            ServiceUriError::ReservedPart { part: '/' }
        );
    }

    #[test]
    fn rejects_an_authority_that_is_not_a_service_name() {
        for (value, expected) in [
            ("mcp://a..b", ServiceNameError::EmptySegment { index: 1 }),
            ("mcp://.a", ServiceNameError::EmptySegment { index: 0 }),
            ("mcp://a.", ServiceNameError::EmptySegment { index: 1 }),
            (
                "mcp://A",
                ServiceNameError::InvalidChar { index: 0, ch: 'A' },
            ),
            (
                "mcp://a_b",
                ServiceNameError::InvalidChar { index: 1, ch: '_' },
            ),
            (
                "mcp://a b",
                ServiceNameError::InvalidChar { index: 1, ch: ' ' },
            ),
        ] {
            assert_eq!(
                uri_error(value),
                ServiceUriError::Authority(expected),
                "{value:?}"
            );
        }
    }

    #[test]
    fn the_scheme_normalizes_and_the_authority_never_does() {
        let parsed = uri("MCP://terminal").expect("the scheme is case-insensitive");
        assert_eq!(parsed.scheme(), UriScheme::Mcp);
        assert_eq!(parsed.as_str(), "mcp://terminal");
        assert_eq!(
            uri_error("MCP://Files"),
            ServiceUriError::Authority(ServiceNameError::InvalidChar { index: 0, ch: 'F' })
        );
    }

    #[test]
    fn scheme_parse_is_case_insensitive_and_closed() {
        assert_eq!(UriScheme::parse("mcp"), Ok(UriScheme::Mcp));
        assert_eq!(UriScheme::parse("MCP"), Ok(UriScheme::Mcp));
        assert_eq!(UriScheme::parse("Panel"), Ok(UriScheme::Panel));
        assert_eq!(
            UriScheme::parse("http"),
            Err(ServiceUriError::UnknownScheme {
                scheme: "http".to_owned()
            })
        );
        assert_eq!(UriScheme::Mcp.as_str(), "mcp");
        assert_eq!(UriScheme::Panel.as_str(), "panel");
        assert_eq!(UriScheme::Panel.to_string(), "panel");
    }

    #[test]
    fn service_uri_serde_is_the_bare_string_and_revalidates() {
        let parsed = uri("mcp://terminal").expect("valid");
        assert_eq!(
            serde_json::to_string(&parsed).expect("serializes"),
            "\"mcp://terminal\""
        );
        assert_eq!(
            serde_json::from_str::<ServiceUri>("\"mcp://terminal\"").expect("deserializes"),
            parsed
        );
        for refused in [
            "\"terminal\"",
            "\"http://x\"",
            "\"mcp://\"",
            "\"mcp://a..b\"",
        ] {
            assert!(
                serde_json::from_str::<ServiceUri>(refused).is_err(),
                "{refused}"
            );
        }
    }

    #[test]
    fn service_ref_round_trips_as_a_versioned_shape() {
        let reference = ServiceRef::new(UriScheme::Mcp, name("terminal"));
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
            "name": DEVICE_ID,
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

    #[test]
    fn service_uri_error_messages_name_the_problem() {
        assert!(ServiceUriError::NotAUri.to_string().contains("://"));
        assert!(ServiceUriError::UnknownScheme {
            scheme: "http".to_owned()
        }
        .to_string()
        .contains("http"));
        assert!(ServiceUriError::MissingAuthority
            .to_string()
            .contains("authority"));
        assert!(ServiceUriError::ReservedPart { part: '?' }
            .to_string()
            .contains('?'));
        let inner = ServiceNameError::EmptySegment { index: 1 };
        assert_eq!(
            ServiceUriError::Authority(inner.clone()).to_string(),
            inner.to_string(),
            "the name error keeps its own message"
        );
    }

    #[test]
    fn the_uri_error_exposes_the_name_error_as_its_source() {
        use std::error::Error;
        let error = ServiceUriError::Authority(ServiceNameError::Empty);
        assert!(error.source().is_some());
        assert!(ServiceUriError::NotAUri.source().is_none());
    }
}
