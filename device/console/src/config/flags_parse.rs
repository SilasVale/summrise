//! The flag table: every option this console reads, and the small checks its values pass.

use super::{
    ConfigError, BIND_FLAG, DATA_FLAG, ENTRY_LISTENER_FLAG, GRANT_KEY_FLAG,
    MESH_BROKER_ALLOW_INSECURE_FLAG, MESH_BROKER_FLAG, MESH_BROKER_PIN_FLAG,
    MESH_BROKER_PIN_NEXT_FLAG, OPERATOR_TOKEN_FLAG, PORT_FLAG, SUBKEY_CERTIFICATE_FLAG,
    SUBKEY_KEY_FLAG, SUBKEY_MIN_EPOCH_FLAG, VERSION_FLAG,
};

pub(super) enum Flag {
    Version,
    OperatorToken,
    GrantKey,
    SubkeyKey,
    SubkeyCertificate,
    SubkeyMinEpoch,
    Data,
    Bind,
    Port,
    MeshBroker,
    MeshBrokerPin,
    MeshBrokerPinNext,
    MeshBrokerAllowInsecure,
    EntryListener,
}

impl Flag {
    pub(super) fn parse(argument: &str) -> Option<Flag> {
        match argument {
            VERSION_FLAG => Some(Flag::Version),
            OPERATOR_TOKEN_FLAG => Some(Flag::OperatorToken),
            GRANT_KEY_FLAG => Some(Flag::GrantKey),
            SUBKEY_KEY_FLAG => Some(Flag::SubkeyKey),
            SUBKEY_CERTIFICATE_FLAG => Some(Flag::SubkeyCertificate),
            SUBKEY_MIN_EPOCH_FLAG => Some(Flag::SubkeyMinEpoch),
            DATA_FLAG => Some(Flag::Data),
            BIND_FLAG => Some(Flag::Bind),
            PORT_FLAG => Some(Flag::Port),
            MESH_BROKER_FLAG => Some(Flag::MeshBroker),
            MESH_BROKER_PIN_FLAG => Some(Flag::MeshBrokerPin),
            MESH_BROKER_PIN_NEXT_FLAG => Some(Flag::MeshBrokerPinNext),
            MESH_BROKER_ALLOW_INSECURE_FLAG => Some(Flag::MeshBrokerAllowInsecure),
            ENTRY_LISTENER_FLAG => Some(Flag::EntryListener),
            _ => None,
        }
    }

    pub(super) fn name(&self) -> &'static str {
        match self {
            Flag::OperatorToken => OPERATOR_TOKEN_FLAG,
            Flag::GrantKey => GRANT_KEY_FLAG,
            Flag::SubkeyKey => SUBKEY_KEY_FLAG,
            Flag::SubkeyCertificate => SUBKEY_CERTIFICATE_FLAG,
            Flag::SubkeyMinEpoch => SUBKEY_MIN_EPOCH_FLAG,
            Flag::Data => DATA_FLAG,
            Flag::Bind => BIND_FLAG,
            Flag::Port => PORT_FLAG,
            Flag::Version => VERSION_FLAG,
            Flag::MeshBroker => MESH_BROKER_FLAG,
            Flag::MeshBrokerPin => MESH_BROKER_PIN_FLAG,
            Flag::MeshBrokerPinNext => MESH_BROKER_PIN_NEXT_FLAG,
            Flag::MeshBrokerAllowInsecure => MESH_BROKER_ALLOW_INSECURE_FLAG,
            Flag::EntryListener => ENTRY_LISTENER_FLAG,
        }
    }
}

/// Parse an on/off switch. A switch is never guessed: anything but the four spellings is an error.
pub(super) fn parse_switch(
    option: &'static str,
    value: &std::ffi::OsStr,
) -> Result<bool, ConfigError> {
    match value.to_str() {
        Some("on") | Some("true") => Ok(true),
        Some("off") | Some("false") => Ok(false),
        _ => Err(ConfigError::Invalid {
            option,
            value: value.to_string_lossy().into_owned(),
            expected: "on or off",
        }),
    }
}
