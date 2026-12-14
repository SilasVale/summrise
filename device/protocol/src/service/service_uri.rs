//! The typed service URI: the namespace's spelling, its scheme and its authority.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{ServiceName, ServiceNameError, UriScheme};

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

#[cfg(test)]
mod tests {
    use super::*;

    use crate::service::MAX_SERVICE_NAME_LEN;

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
