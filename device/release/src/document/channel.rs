//! The release channel a document names, and the device's reading of it: `stable` and
//! `canary`, in the wire spelling and in the operator's.
//!
//! Split from `document.rs` (second cut). `super::*` brings the parent imports.

use super::*;

/// The release channel a document belongs to.
///
/// Channels are values, not deployments (design §6): the same artifact and the same document shape
/// serve both, and the channel decides who may install it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// The channel every device follows.
    Stable,
    /// The channel a device opts into; it accepts stable documents too.
    Canary,
}

impl Channel {
    /// The lowercase spelling used on the wire and in the signed message.
    pub const fn as_str(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Canary => "canary",
        }
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Channel {
    type Err = ReleaseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "stable" => Ok(Channel::Stable),
            "canary" => Ok(Channel::Canary),
            other => Err(ReleaseError::UnknownChannel(other.to_owned())),
        }
    }
}
