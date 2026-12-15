//! The command-line flags and the value parsers behind them.
//!
//! [`Flag`] names every accepted argument so an unknown one is refused by name; the parsers turn
//! one raw value into the typed fact it must be, or refuse it with the sentence the operator
//! sees. Kept apart from the `Config` assembly that consumes them.

use std::ffi::OsString;
use std::net::{IpAddr, SocketAddr};

use summrise_release::Channel;

use super::{
    ConfigError, CONSOLE_TOKEN_FLAG, CONSOLE_URL_FLAG, ENTRY_BIND_FLAG, ENTRY_HOST_FLAG,
    ENTRY_TRUSTED_PROXY_FLAG, MESH_BROKERS_FLAG, MESH_BROKER_ALLOW_INSECURE_FLAG, MESH_BROKER_FLAG,
    MESH_BROKER_PIN_FLAG, MESH_BROKER_PIN_NEXT_FLAG, MESH_RELAYS_FLAG, MESH_RELAY_FLAG,
    MESH_STUN_FLAG, ROLE_FLAG, ROOT_PUBLIC_KEY_FILE_FLAG, SUBKEY_CERTIFICATE_FILE_FLAG,
    SUBKEY_KEY_FILE_FLAG, SUBKEY_MIN_EPOCH_FLAG,
};

/// The flags the app accepts, so an unknown argument can be refused by name.
#[derive(Clone, Copy)]
pub(super) enum Flag {
    Install,
    Data,
    Port,
    TokenFile,
    FilesRoot,
    FilesSharedRoot,
    ReleaseVersion,
    ReleaseSha,
    ReleaseChannel,
    ConsoleUrl,
    ConsoleToken,
    MeshBroker,
    MeshBrokers,
    MeshRelay,
    MeshRelays,
    MeshStun,
    MeshBrokerPin,
    MeshBrokerPinNext,
    MeshBrokerAllowInsecure,
    EntryBind,
    EntryHost,
    EntryTrustedProxy,
    Role,
    SubkeyKeyFile,
    SubkeyCertificateFile,
    RootPublicKeyFile,
    SubkeyMinEpoch,
}

impl Flag {
    pub(super) fn parse(argument: &str) -> Option<Flag> {
        match argument {
            "--install" => Some(Flag::Install),
            "--data" => Some(Flag::Data),
            "--port" => Some(Flag::Port),
            "--token-file" => Some(Flag::TokenFile),
            "--files-root" => Some(Flag::FilesRoot),
            "--files-shared-root" => Some(Flag::FilesSharedRoot),
            "--release-version" => Some(Flag::ReleaseVersion),
            "--release-sha" => Some(Flag::ReleaseSha),
            "--release-channel" => Some(Flag::ReleaseChannel),
            CONSOLE_URL_FLAG => Some(Flag::ConsoleUrl),
            CONSOLE_TOKEN_FLAG => Some(Flag::ConsoleToken),
            MESH_BROKER_FLAG => Some(Flag::MeshBroker),
            MESH_BROKERS_FLAG => Some(Flag::MeshBrokers),
            MESH_RELAY_FLAG => Some(Flag::MeshRelay),
            MESH_RELAYS_FLAG => Some(Flag::MeshRelays),
            MESH_STUN_FLAG => Some(Flag::MeshStun),
            MESH_BROKER_PIN_FLAG => Some(Flag::MeshBrokerPin),
            MESH_BROKER_PIN_NEXT_FLAG => Some(Flag::MeshBrokerPinNext),
            MESH_BROKER_ALLOW_INSECURE_FLAG => Some(Flag::MeshBrokerAllowInsecure),
            ENTRY_BIND_FLAG => Some(Flag::EntryBind),
            ENTRY_HOST_FLAG => Some(Flag::EntryHost),
            ENTRY_TRUSTED_PROXY_FLAG => Some(Flag::EntryTrustedProxy),
            ROLE_FLAG => Some(Flag::Role),
            SUBKEY_KEY_FILE_FLAG => Some(Flag::SubkeyKeyFile),
            SUBKEY_CERTIFICATE_FILE_FLAG => Some(Flag::SubkeyCertificateFile),
            ROOT_PUBLIC_KEY_FILE_FLAG => Some(Flag::RootPublicKeyFile),
            SUBKEY_MIN_EPOCH_FLAG => Some(Flag::SubkeyMinEpoch),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Flag::Install => "--install",
            Flag::Data => "--data",
            Flag::Port => "--port",
            Flag::TokenFile => "--token-file",
            Flag::FilesRoot => "--files-root",
            Flag::FilesSharedRoot => "--files-shared-root",
            Flag::ReleaseVersion => "--release-version",
            Flag::ReleaseSha => "--release-sha",
            Flag::ReleaseChannel => "--release-channel",
            Flag::ConsoleUrl => CONSOLE_URL_FLAG,
            Flag::ConsoleToken => CONSOLE_TOKEN_FLAG,
            Flag::MeshBroker => MESH_BROKER_FLAG,
            Flag::MeshBrokers => MESH_BROKERS_FLAG,
            Flag::MeshRelay => MESH_RELAY_FLAG,
            Flag::MeshRelays => MESH_RELAYS_FLAG,
            Flag::MeshStun => MESH_STUN_FLAG,
            Flag::MeshBrokerPin => MESH_BROKER_PIN_FLAG,
            Flag::MeshBrokerPinNext => MESH_BROKER_PIN_NEXT_FLAG,
            Flag::MeshBrokerAllowInsecure => MESH_BROKER_ALLOW_INSECURE_FLAG,
            Flag::EntryBind => ENTRY_BIND_FLAG,
            Flag::EntryHost => ENTRY_HOST_FLAG,
            Flag::EntryTrustedProxy => ENTRY_TRUSTED_PROXY_FLAG,
            Flag::Role => ROLE_FLAG,
            Flag::SubkeyKeyFile => SUBKEY_KEY_FILE_FLAG,
            Flag::SubkeyCertificateFile => SUBKEY_CERTIFICATE_FILE_FLAG,
            Flag::RootPublicKeyFile => ROOT_PUBLIC_KEY_FILE_FLAG,
            Flag::SubkeyMinEpoch => SUBKEY_MIN_EPOCH_FLAG,
        }
    }
}

/// Fold a legacy single-endpoint member and its list member into the list the
/// mesh reads.
///
/// A legacy single endpoint is the one-element set: when both are present they
/// must name exactly that one endpoint, because a binary that only knows the
/// legacy member would otherwise talk to a different mesh than this one.
pub(super) fn reconcile_endpoints(
    legacy: Option<String>,
    list: Option<String>,
    list_option: &'static str,
) -> Result<Option<String>, ConfigError> {
    match (legacy, list) {
        (Some(one), Some(many)) => {
            let mut entries = many
                .split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty());
            if entries.next() != Some(one.trim()) || entries.next().is_some() {
                return Err(ConfigError::Invalid {
                    option: list_option,
                    value: many,
                    expected: "the same single endpoint as the legacy member, or no legacy member",
                });
            }
            Ok(Some(many))
        }
        (Some(one), None) => Ok(Some(one)),
        (None, Some(many)) => Ok(Some(many)),
        (None, None) => Ok(None),
    }
}

pub(super) fn parse_port(value: &OsString) -> Result<u16, ConfigError> {
    let text = value.to_str().ok_or_else(|| ConfigError::Invalid {
        option: "--port",
        value: value.to_string_lossy().into_owned(),
        expected: "a number between 0 and 65535",
    })?;
    text.parse::<u16>().map_err(|_| ConfigError::Invalid {
        option: "--port",
        value: text.to_owned(),
        expected: "a number between 0 and 65535",
    })
}

pub(super) fn parse_socket_addr(
    value: &OsString,
    option: &'static str,
) -> Result<SocketAddr, ConfigError> {
    let text = value.to_str().ok_or_else(|| ConfigError::Invalid {
        option,
        value: value.to_string_lossy().into_owned(),
        expected: "an address:port, like 0.0.0.0:7738",
    })?;
    text.parse::<SocketAddr>()
        .map_err(|_| ConfigError::Invalid {
            option,
            value: text.to_owned(),
            expected: "an address:port, like 0.0.0.0:7738",
        })
}

pub(super) fn parse_ip_addr(value: &OsString, option: &'static str) -> Result<IpAddr, ConfigError> {
    let text = value.to_str().ok_or_else(|| ConfigError::Invalid {
        option,
        value: value.to_string_lossy().into_owned(),
        expected: "an IP address",
    })?;
    text.parse::<IpAddr>().map_err(|_| ConfigError::Invalid {
        option,
        value: text.to_owned(),
        expected: "an IP address",
    })
}

pub(super) fn text_value(value: &OsString, option: &'static str) -> Result<String, ConfigError> {
    value
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| ConfigError::Invalid {
            option,
            value: value.to_string_lossy().into_owned(),
            expected: "UTF-8 text",
        })
}

/// Parse a release channel by the two names the signed sidecar may carry.
///
/// The channel is part of the signed release identity, so an unknown spelling is a configuration
/// error naming the flag, not a value the document records and the update decision later trips on.
pub(super) fn parse_channel(value: &OsString) -> Result<Channel, ConfigError> {
    let text = value.to_str().ok_or_else(|| ConfigError::Invalid {
        option: "--release-channel",
        value: value.to_string_lossy().into_owned(),
        expected: "stable or canary",
    })?;
    text.parse::<Channel>().map_err(|_| ConfigError::Invalid {
        option: "--release-channel",
        value: text.to_owned(),
        expected: "stable or canary",
    })
}
