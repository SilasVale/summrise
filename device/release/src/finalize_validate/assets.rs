//! The asset half of the finalize validators: `pin` (regular-file
//! hashing) and `names` (the expected asset name set). Extracted verbatim
//! from `finalize_validate.rs` as the last split cut; the parent module
//! header keeps the pack/deviation register and re-exports the public
//! names so their module paths are unchanged.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use crate::sign::sha256_hex;

use super::core::need;
use super::py_value::{py_str, require_key, require_object};
use super::FinalizeValidateError;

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

/// `names(c)`: the 12 expected asset names for the config's version/channel (the C5e interim
/// set: launch, device and setup; `shell` and `console` are retired. R1 later moves this to the
/// 8-role / 22-asset set).
pub fn names(config: &Value) -> Result<BTreeSet<String>, FinalizeValidateError> {
    require_object(config)?;
    let version = require_key(config, "version").map(py_str)?;
    let channel = require_key(config, "channel").map(py_str)?;
    let mut stems = Vec::new();
    for role in ["launch", "device"] {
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
