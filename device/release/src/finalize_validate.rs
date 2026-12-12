//! Offline validator port of `scripts/finalize-release.py` (py Slice-6, pack
//! `round18/cont-971672ab/l43-py-s6-pack.md`). Only the validator/authority
//! function group is ported (`validate_config`, `precheck_authority`,
//! `validate_authority`, `validate_mapping` plus their helpers); the network
//! publication orchestration in `run()`/`main()` is out of scope (pack §8).
//!
//! Python semantics are reproduced deliberately, including the three numeric
//! classes of pack §2: strict `type(x) is int` fields, equality-typed fields
//! (`True == 1`, `1.0 == 1` pass), and strict `is` boolean fields. A Python
//! `KeyError`/`TypeError`/`AttributeError` inside a validator maps to
//! [`FinalizeValidateError::Generic`], mirroring the catch-all in the Python
//! `main()` (`invalid local configuration or operation`); a `Refusal` maps to
//! [`FinalizeValidateError::Refusal`] with the message verbatim.
//!
//! Known deviation (pack §2/§3-11): `serde_json` without arbitrary precision
//! parses integers outside `u64`/`i64` as `f64`, so equality between two
//! distinct huge integers that round to the same `f64` can pass where Python
//! (unbounded int) refuses, and a strict-int field holding such a literal is
//! refused. Pinned by the `authority_bigint_id_deviation` corpus case.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use crate::sign::sha256_hex;

mod authority;
mod config;
mod core;
mod fullmatch;
mod mapping;
mod paths;
mod py_value;

use core::need;
use py_value::{py_str, require_key, require_object};

pub use authority::{
    authority_message, authority_shas, precheck_authority, validate_authority, AuthorityShas,
};
pub use config::{asset_map, validate_config, AssetEntry};
pub use core::{
    FinalizeValidateError, TrustedPins, GENERIC_MESSAGE, TRUSTED_CLI, TRUSTED_CLI_BYTES,
    TRUSTED_CLI_SHA, TRUSTED_HELPER, TRUSTED_HELPER_SHA,
};
pub use mapping::{native_redirect_allowed, validate_mapping};

pub const ORIGIN: &str = "https://console.saisi.online/installers/releases";
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;

/// `pin(path)`: refuse symlink/non-regular input, return `{sha256, bytes}`.
pub fn pin(path: &Path) -> Result<Value, FinalizeValidateError> {
    let is_link = path
        .symlink_metadata()
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false);
    need(path.is_file() && !is_link, "non-regular input")?;
    let bytes = std::fs::read(path).map_err(|_| FinalizeValidateError::Generic)?;
    Ok(serde_json::json!({
        "sha256": sha256_hex(&bytes),
        "bytes": bytes.len(),
    }))
}

/// `names(c)`: the 16 expected asset names for the config's version/channel.
pub fn names(config: &Value) -> Result<BTreeSet<String>, FinalizeValidateError> {
    require_object(config)?;
    let version = require_key(config, "version").map(py_str)?;
    let channel = require_key(config, "channel").map(py_str)?;
    let mut stems = Vec::new();
    for role in ["launch", "device", "console", "shell"] {
        stems.push(format!("summrise-{role}-{version}-{channel}"));
    }
    stems.push(format!("SummriseSetup-{version}-{channel}"));
    let mut set = BTreeSet::new();
    for stem in &stems {
        set.insert(format!("{stem}.exe"));
        set.insert(format!("{stem}.sidecar.json"));
    }
    set.insert(format!("release-{version}-{channel}.json"));
    set.insert(format!("release-{version}-{channel}.sidecar.json"));
    for extra in [
        "inventory.json",
        "inventory.sidecar.json",
        "SHA256SUMS",
        "READY",
    ] {
        set.insert(extra.to_string());
    }
    Ok(set)
}
