//! The panel door's device argument and the bounded refusals it can produce.

use summrise_protocol::{ServiceUri, UriScheme};

use super::flags_parse::validate_device_id;

/// The panel door's device argument, in either spelling: a bare 64-hex id or `panel://<id>`.
///
/// The scheme belongs to the door (ADR D7): `mcp://` addresses the service namespace and is
/// refused here before any lookup. A URI's authority is the one `ServiceName` production, but the
/// panel requires a device id (P6), so a service name in that position is not a fallback. A bare
/// value keeps today's rule byte for byte.
pub fn panel_device(value: &str) -> Result<&str, PanelDeviceError> {
    if !value.contains("://") {
        return validate_device_id(value)
            .map(|()| value)
            .map_err(|()| PanelDeviceError::NotADeviceId);
    }
    let uri = ServiceUri::parse(value).map_err(|_| PanelDeviceError::Malformed)?;
    if uri.scheme() != UriScheme::Panel {
        return Err(PanelDeviceError::WrongDoor);
    }
    // The grammar has rejected every extra character, so the authority is exactly the tail of
    // the caller's value: returning a slice of the input keeps the answer borrowed from `value`.
    let id = value
        .split_once("://")
        .map(|(_, authority)| authority)
        .ok_or(PanelDeviceError::Malformed)?;
    validate_device_id(id)
        .map(|()| id)
        .map_err(|()| PanelDeviceError::NotADeviceId)
}

/// Why a panel-door device argument was refused. Every answer is bounded: no device, workspace
/// or service name is echoed back to the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelDeviceError {
    /// A bare or `panel://` value that is not a device id.
    NotADeviceId,
    /// `mcp://` (or another service scheme) at the panel door.
    WrongDoor,
    /// The marker was present but the URI itself was not well formed.
    Malformed,
}

impl PanelDeviceError {
    pub fn code(self) -> &'static str {
        match self {
            Self::WrongDoor => "wrong_door",
            _ => "invalid_service_uri",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::WrongDoor => "mcp:// addresses an MCP service; pass panel:// or a device id",
            Self::NotADeviceId => {
                "a panel address names one device id: 64 lowercase hex characters"
            }
            Self::Malformed => "that is not a v1 service address; pass panel://<device id>",
        }
    }

    pub(super) fn expected(self) -> &'static str {
        self.detail()
    }
}
