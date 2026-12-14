//! The scheme a service URI carries: the two doors of the product.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::ServiceUriError;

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

impl fmt::Display for UriScheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
