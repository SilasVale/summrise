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
use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::sign::sha256_hex;

mod authority;
mod config;
mod py_value;

use py_value::{get, null_value, py_eq, py_str, require_key, require_object};

pub use authority::{
    authority_message, authority_shas, precheck_authority, validate_authority, AuthorityShas,
};
pub use config::{asset_map, validate_config, AssetEntry};

pub const ORIGIN: &str = "https://console.saisi.online/installers/releases";
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;
// The trusted pins below are a port of `scripts/finalize-release.py`: that script is
// the single authority for their values, and this side must never drift from it.
// `trusted_pins_match_python_finalizer` in `tests/finalize_check_cli.rs` parses the
// Python source and fails on any disagreement.
pub const TRUSTED_HELPER: &str = "/home/zss/summrise-product/.superpowers/sdd/continuation-cad0a3a9/full-product-ui-refactor/a3-redesign/continuation-e7a56696/release-bundle-prep/revision-8/helper/stage-release-bundle.py";
pub const TRUSTED_HELPER_SHA: &str =
    "6931397262940d2b86dc348c16cc25c2462b484858e1dea3d73f16ab30590282";
pub const TRUSTED_CLI: &str = "/home/zss/summrise-product/.superpowers/sdd/continuation-cad0a3a9/full-product-ui-refactor/a3-redesign/continuation-e7a56696/trusted-cli-copy-2/summrise-release";
pub const TRUSTED_CLI_SHA: &str =
    "699b07634285d39cb17d9d27b5bfe44b2182a125622bdedcc5f70fbf45f89764";
pub const TRUSTED_CLI_BYTES: u64 = 1229752;

pub const GENERIC_MESSAGE: &str = "invalid local configuration or operation";

/// The trusted pins `validate_config` compares against. Production defaults
/// are the Python module constants; the seam's `--allow-trusted-injection`
/// switch (pack §5 M-5) may override fields individually.
#[derive(Debug, Clone)]
pub struct TrustedPins {
    pub helper_path: String,
    pub helper_sha256: String,
    pub signer_path: String,
    pub signer_sha256: String,
    pub signer_bytes: Value,
}

impl Default for TrustedPins {
    fn default() -> Self {
        Self {
            helper_path: TRUSTED_HELPER.to_string(),
            helper_sha256: TRUSTED_HELPER_SHA.to_string(),
            signer_path: TRUSTED_CLI.to_string(),
            signer_sha256: TRUSTED_CLI_SHA.to_string(),
            signer_bytes: Value::from(TRUSTED_CLI_BYTES),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinalizeValidateError {
    /// Python `Refusal` with its message verbatim.
    Refusal(String),
    /// Python catch-all (`except Exception` in `main()`).
    Generic,
}

impl FinalizeValidateError {
    pub fn message(&self) -> String {
        match self {
            Self::Refusal(message) => message.clone(),
            Self::Generic => GENERIC_MESSAGE.to_string(),
        }
    }
}

impl fmt::Display for FinalizeValidateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for FinalizeValidateError {}

fn refusal(message: impl Into<String>) -> FinalizeValidateError {
    FinalizeValidateError::Refusal(message.into())
}

fn need(condition: bool, message: impl Into<String>) -> Result<(), FinalizeValidateError> {
    if condition {
        Ok(())
    } else {
        Err(refusal(message))
    }
}

fn get_str_for_regex(object: &Value, key: &str) -> Result<String, FinalizeValidateError> {
    match get(object, key) {
        None => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(FinalizeValidateError::Generic),
    }
}

fn fullmatch_char_class(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

fn fullmatch_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .chars()
            .all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch))
}

fn fullmatch_version(text: &str) -> bool {
    let mut parts = text.split('.');
    let count = 3;
    for _ in 0..count {
        let Some(part) = parts.next() else {
            return false;
        };
        let valid = match part {
            "0" => true,
            _ => {
                !part.is_empty()
                    && part.as_bytes()[0] != b'0'
                    && part.chars().all(|ch| ch.is_ascii_digit())
            }
        };
        if !valid {
            return false;
        }
    }
    parts.next().is_none()
}

fn fullmatch_repository(text: &str) -> bool {
    let Some((left, right)) = text.split_once('/') else {
        return false;
    };
    fullmatch_char_class(left) && fullmatch_char_class(right)
}

/// `path.resolve()` non-strict (pack §5 I-2): longest existing prefix is
/// canonicalized (symlinks expanded), the remainder is normalized
/// lexically. Pure lexical normalization would falsely pass a missing path
/// beneath a symlinked parent.
fn nonstrict_resolve(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let components: Vec<Component<'_>> = absolute.components().collect();
    // Longest existing prefix (by symlink_metadata presence).
    let mut prefix_len = 1; // at least the root
    let mut candidate = PathBuf::from("/");
    for component in &components {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                // `..` stops the existing-prefix scan lexically below; the
                // remainder pass applies it. Break to keep prefix canonical.
                break;
            }
            Component::Normal(part) => {
                let next = candidate.join(part);
                if next.symlink_metadata().is_ok() {
                    candidate = next;
                    prefix_len += 1;
                } else {
                    break;
                }
            }
            Component::Prefix(_) => {}
        }
    }
    let mut resolved = candidate
        .canonicalize()
        .unwrap_or_else(|_| lexical_normalize(&candidate));
    for component in &components[prefix_len.min(components.len())..] {
        match component {
            Component::Normal(part) => resolved.push(part),
            Component::ParentDir => {
                resolved.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    resolved
}

/// Lexical `PurePosixPath` normalization: `.` and duplicate separators
/// removed, `..` kept. `Path::components` already performs most of this for
/// absolute paths; rebuilding from components pins the form down.
fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => out.push(".."),
            Component::Normal(part) => out.push(part),
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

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

/// `authority_shas(c, snapshot)`: live snapshot wins over the nested
/// `authority` object, which wins over top-level keys; source is always
/// `c.source_sha`. Python `or` fallthrough (empty string falls back) is
/// reproduced via [`py_or3`].

/// `native_redirect_allowed(origin, next_url)`.
pub fn native_redirect_allowed(origin: &str, next_url: &str) -> Result<(), FinalizeValidateError> {
    let message = "native redirect scheme/host differs";
    let (Ok(a), Ok(b)) = (::url::Url::parse(origin), ::url::Url::parse(next_url)) else {
        return Err(refusal(message));
    };
    let ok = b.scheme() == a.scheme()
        && a.scheme() == "https"
        && b.host_str() == a.host_str()
        && b.username().is_empty()
        && b.password().is_none();
    need(ok, message)
}

fn get_string_or_empty(object: &Value, key: &str) -> String {
    match get(object, key) {
        None => String::new(),
        Some(value) => py_str(value),
    }
}

fn is_relative_to(path: &Path, root: &Path) -> bool {
    let path_components: Vec<Component<'_>> = path.components().collect();
    let root_components: Vec<Component<'_>> = root.components().collect();
    path_components.len() >= root_components.len()
        && path_components[..root_components.len()] == root_components[..]
}

/// `validate_mapping(c)`: returns the mapping object on success.
/// Filesystem failures follow the source order/messages (pack §3-9):
/// receipt pinning happens before the (second) receipt read, so a
/// malformed receipt with a correct pin falls into the generic catch-all.
pub fn validate_mapping(config: &Value) -> Result<Value, FinalizeValidateError> {
    require_object(config)?;
    let mapping = get(config, "mapping").cloned().unwrap_or_else(null_value);
    let confirmed = matches!(get(&mapping, "confirmed"), Some(Value::Bool(true)));
    need(
        mapping.is_object() && confirmed,
        "production mapping remains unknown",
    )?;
    need(
        get(&mapping, "kind").is_some_and(|value| py_eq(value, &Value::from("nginx-static-v1"))),
        "production mapping kind differs",
    )?;
    let root_text = get_string_or_empty(&mapping, "artifact_root");
    let root = Path::new(&root_text).to_path_buf();
    let root_lexical = lexical_normalize(&root);
    need(
        root.is_absolute() && root.is_dir() && nonstrict_resolve(&root) == root_lexical,
        "production artifact root missing or not canonical",
    )?;
    for ancestor in root_lexical.ancestors() {
        let is_link = ancestor
            .symlink_metadata()
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        need(!is_link, "production root contains symlink")?;
    }
    let pointer_text = get_string_or_empty(&mapping, "pointer_path");
    let pointer = Path::new(&pointer_text).to_path_buf();
    let pointer_parent = pointer
        .parent()
        .map_or_else(|| pointer.clone(), Path::to_path_buf);
    need(
        pointer.is_absolute()
            && pointer_parent.is_dir()
            && !is_relative_to(&pointer, &root_lexical),
        "pointer path missing or inside the public root",
    )?;
    let receipt_text = get_string_or_empty(&mapping, "receipt_path");
    let receipt = Path::new(&receipt_text).to_path_buf();
    let pin_matches = if receipt.is_absolute() {
        let actual = pin(&receipt)?;
        py_eq(
            &actual,
            get(&mapping, "receipt_pin").unwrap_or(&Value::Null),
        )
    } else {
        false
    };
    need(pin_matches, "mapping receipt pin differs")?;
    // The source reads the receipt a second time (`json.loads` after `pin`);
    // a malformed body or a non-object body is a catch-all generic there.
    let body_bytes = std::fs::read(&receipt).map_err(|_| FinalizeValidateError::Generic)?;
    let body: Value =
        serde_json::from_slice(&body_bytes).map_err(|_| FinalizeValidateError::Generic)?;
    require_object(&body)?;
    let null = Value::Null;
    need(
        py_eq(
            get(&body, "root_author").unwrap_or(&null),
            &Value::from("lead"),
        ) && matches!(get(&body, "confirmed"), Some(Value::Bool(true)))
            && py_eq(
                get(&body, "artifact_root").unwrap_or(&null),
                &Value::from(root_lexical.to_string_lossy().into_owned()),
            )
            && py_eq(
                get(&body, "artifact_origin").unwrap_or(&null),
                &Value::from(ORIGIN),
            ),
        "mapping receipt differs",
    )?;
    let channel_value = require_key(config, "channel")?.clone();
    let channel = match &channel_value {
        Value::String(text) => text.clone(),
        _ => return Err(FinalizeValidateError::Generic),
    };
    let expected_url = format!("https://console.saisi.online/installers/release-{channel}.json");
    need(
        get(&mapping, "pointer_url")
            .is_some_and(|value| py_eq(value, &Value::from(expected_url.as_str()))),
        "channel pointer URL differs",
    )?;
    let pointer_url = require_key(&mapping, "pointer_url")?.clone();
    let pointer_url_text = match &pointer_url {
        Value::String(text) => text.clone(),
        _ => return Err(FinalizeValidateError::Generic),
    };
    native_redirect_allowed(ORIGIN, &pointer_url_text)?;
    Ok(mapping)
}
