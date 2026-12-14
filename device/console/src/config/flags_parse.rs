//! The flag table: every option this console reads, and the small checks its values pass.

use super::{
    ConfigError, ACCESS_AUD_FLAG, ACCESS_ISSUER_FLAG, ACCESS_JWKS_FLAG, BIND_FLAG, DATA_FLAG,
    ENTRY_LISTENER_FLAG, GRANT_KEY_FLAG, MESH_BROKER_ALLOW_INSECURE_FLAG, MESH_BROKER_FLAG,
    MESH_BROKER_PIN_FLAG, MESH_BROKER_PIN_NEXT_FLAG, OPERATOR_TOKEN_FLAG, OPS_DEVICE_TOKEN_FLAG,
    OPS_FRAME_DEVICE_FLAG, OPS_FRAME_UPSTREAM_FLAG, OPS_TAKEOVER_FLAG, OPS_VIEW_FLAG, PORT_FLAG,
    SUBKEY_CERTIFICATE_FLAG, SUBKEY_KEY_FLAG, SUBKEY_MIN_EPOCH_FLAG, TRUSTED_PROXY_FLAG,
    VERSION_FLAG,
};

pub(super) enum Flag {
    AccessJwks,
    AccessAud,
    AccessIssuer,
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
    TrustedProxy,
    OpsView,
    OpsTakeover,
    OpsFrameUpstream,
    OpsDeviceToken,
    OpsFrameDevice,
    EntryListener,
}

impl Flag {
    pub(super) fn parse(argument: &str) -> Option<Flag> {
        match argument {
            ACCESS_JWKS_FLAG => Some(Flag::AccessJwks),
            ACCESS_AUD_FLAG => Some(Flag::AccessAud),
            ACCESS_ISSUER_FLAG => Some(Flag::AccessIssuer),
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
            TRUSTED_PROXY_FLAG => Some(Flag::TrustedProxy),
            OPS_VIEW_FLAG => Some(Flag::OpsView),
            OPS_TAKEOVER_FLAG => Some(Flag::OpsTakeover),
            ENTRY_LISTENER_FLAG => Some(Flag::EntryListener),
            OPS_FRAME_UPSTREAM_FLAG => Some(Flag::OpsFrameUpstream),
            OPS_DEVICE_TOKEN_FLAG => Some(Flag::OpsDeviceToken),
            OPS_FRAME_DEVICE_FLAG => Some(Flag::OpsFrameDevice),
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
            Flag::AccessJwks => ACCESS_JWKS_FLAG,
            Flag::AccessAud => ACCESS_AUD_FLAG,
            Flag::AccessIssuer => ACCESS_ISSUER_FLAG,
            Flag::MeshBroker => MESH_BROKER_FLAG,
            Flag::MeshBrokerPin => MESH_BROKER_PIN_FLAG,
            Flag::MeshBrokerPinNext => MESH_BROKER_PIN_NEXT_FLAG,
            Flag::MeshBrokerAllowInsecure => MESH_BROKER_ALLOW_INSECURE_FLAG,
            Flag::TrustedProxy => TRUSTED_PROXY_FLAG,
            Flag::OpsView => OPS_VIEW_FLAG,
            Flag::OpsTakeover => OPS_TAKEOVER_FLAG,
            Flag::EntryListener => ENTRY_LISTENER_FLAG,
            Flag::OpsFrameUpstream => OPS_FRAME_UPSTREAM_FLAG,
            Flag::OpsDeviceToken => OPS_DEVICE_TOKEN_FLAG,
            Flag::OpsFrameDevice => OPS_FRAME_DEVICE_FLAG,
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

/// Validate a frame upstream: a WebSocket URL with a host and no userinfo.
///
/// The relay dials this one URL for the process's lifetime, so a typo must be a startup error rather
/// than a feed that silently never connects. `ws`/`wss` only: the frame hop is a WebSocket, and an
/// `http` URL here would be a different kind of request than the handshake this code performs.
pub(super) fn validate_frame_upstream(value: &str) -> Result<String, ()> {
    if !(value.starts_with("ws://") || value.starts_with("wss://")) {
        return Err(());
    }
    let authority = value
        .split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
        .unwrap_or_default();
    // A host is required, and userinfo is a credential in a URL that ends up in logs.
    if authority.is_empty() || authority.contains('@') {
        return Err(());
    }
    value
        .parse::<axum::http::Uri>()
        .map(|_| value.to_owned())
        .map_err(|_| ())
}

/// Validate a device id: 64 lowercase hex characters, the identity public key's spelling.
///
/// A typo must be a startup error rather than a feed that silently 403s: the device compares the
/// id byte for byte.
pub(super) fn validate_device_id(value: &str) -> Result<(), ()> {
    let lowercase_hex = value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'));
    if value.len() == 64 && lowercase_hex && crate::hex::decode_32(value).is_some() {
        Ok(())
    } else {
        Err(())
    }
}
