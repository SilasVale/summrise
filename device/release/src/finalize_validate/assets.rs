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

fn artifact_name(role: &str, version: &str, channel: &str) -> String {
    match role {
        "desktop" => format!("SummriseDesktop-{version}-{channel}.zip"),
        "hub" | "broker" | "relay" => {
            format!("summrise-{role}-{version}-{channel}-linux-x86_64")
        }
        _ => format!("summrise-{role}-{version}-{channel}.exe"),
    }
}

fn sidecar_name(name: &str) -> String {
    for extension in [".exe", ".zip", ".json"] {
        if let Some(stem) = name.strip_suffix(extension) {
            return format!("{stem}.sidecar.json");
        }
    }
    format!("{name}.sidecar.json")
}

/// `names(c)`: the 22 expected asset names for the config's version/channel (final 2.1.0
/// 8-role set: launch, device, helper, desktop, hub, broker, relay, setup; 8 * 2 + 6).
pub fn names(config: &Value) -> Result<BTreeSet<String>, FinalizeValidateError> {
    require_object(config)?;
    let version = require_key(config, "version").map(py_str)?;
    let channel = require_key(config, "channel").map(py_str)?;
    let mut stems = Vec::new();
    for role in [
        "launch", "device", "helper", "desktop", "hub", "broker", "relay",
    ] {
        stems.push(artifact_name(role, &version, &channel));
    }
    stems.push(format!("SummriseSetup-{version}-{channel}.exe"));
    let mut set = BTreeSet::new();
    for stem in &stems {
        set.insert(stem.clone());
        set.insert(sidecar_name(stem));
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
