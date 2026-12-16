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
mod parse;
mod secrets;
mod types;

pub use flags::{
    default_version, BIND_FLAG, DATA_FLAG, DEFAULT_BIND, DEFAULT_PORT, ENTRY_LISTENER_FLAG,
    GRANT_KEY_FLAG, MESH_BROKER_ALLOW_INSECURE_FLAG, MESH_BROKER_FLAG, MESH_BROKER_PIN_FLAG,
    MESH_BROKER_PIN_NEXT_FLAG, OPERATOR_TOKEN_FLAG, PORT_FLAG, SUBKEY_CERTIFICATE_FLAG,
    SUBKEY_KEY_FLAG, SUBKEY_MIN_EPOCH_FLAG, VERSION_FLAG,
};

pub use types::{Config, ConfigError, SubkeyConfig};

use flags_parse::{parse_switch, Flag};

pub use secrets::StartupError;

pub(crate) use secrets::{load_grant_key, load_operator_token, load_subkey};

#[cfg(test)]
mod tests;
