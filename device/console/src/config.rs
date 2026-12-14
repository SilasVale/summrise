//! Command line and startup configuration.
//!
//! The console has exactly three facts to be told: where the operator's secret is, where the grant
//! signing key is, and where the registry lives. A missing secret file is a startup error naming the
//! flag that named it, because a console that starts without a usable credential fails open in a way
//! nobody notices until the first request.

#[cfg(test)]
use std::path::PathBuf;

mod flags;
mod flags_parse;
mod panel_device;
mod parse;
mod secrets;
mod types;

pub use flags::{
    default_version, ACCESS_AUD_FLAG, ACCESS_ISSUER_FLAG, ACCESS_JWKS_FLAG, BIND_FLAG, DATA_FLAG,
    DEFAULT_BIND, DEFAULT_PORT, ENTRY_LISTENER_FLAG, GRANT_KEY_FLAG,
    MESH_BROKER_ALLOW_INSECURE_FLAG, MESH_BROKER_FLAG, MESH_BROKER_PIN_FLAG,
    MESH_BROKER_PIN_NEXT_FLAG, OPERATOR_TOKEN_FLAG, OPS_DEVICE_TOKEN_FLAG, OPS_FRAME_DEVICE_FLAG,
    OPS_FRAME_UPSTREAM_FLAG, OPS_TAKEOVER_FLAG, OPS_VIEW_FLAG, PORT_FLAG, SUBKEY_CERTIFICATE_FLAG,
    SUBKEY_KEY_FLAG, SUBKEY_MIN_EPOCH_FLAG, TRUSTED_PROXY_FLAG, VERSION_FLAG,
};

pub use types::{AccessConfig, Config, ConfigError, OpsPolicy, SubkeyConfig};

use flags_parse::{parse_switch, validate_frame_upstream, Flag};

pub use panel_device::{panel_device, PanelDeviceError};

pub use secrets::StartupError;

pub(crate) use secrets::{
    check_private_file, load_grant_key, load_operator_token, load_ops_device_token, load_subkey,
};

#[cfg(test)]
mod tests;
