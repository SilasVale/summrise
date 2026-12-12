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

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::sign::sha256_hex;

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

/// The four authority SHAs (`authority_shas` return shape). Missing values
/// are JSON `null`, mirroring Python `None` from `.get`.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthorityShas {
    pub main: Value,
    pub tag: Value,
    pub source: Value,
    pub draft_target: Value,
}

impl AuthorityShas {
    pub fn null() -> Self {
        Self {
            main: Value::Null,
            tag: Value::Null,
            source: Value::Null,
            draft_target: Value::Null,
        }
    }

    pub fn values(&self) -> [&Value; 4] {
        [&self.main, &self.tag, &self.source, &self.draft_target]
    }
}

fn null_value() -> Value {
    Value::Null
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|map| map.get(key))
}

/// `c[key]` in Python: a missing key is a `KeyError` -> generic.
fn require_key<'a>(value: &'a Value, key: &str) -> Result<&'a Value, FinalizeValidateError> {
    get(value, key).ok_or(FinalizeValidateError::Generic)
}

fn require_object(value: &Value) -> Result<(), FinalizeValidateError> {
    if value.is_object() {
        Ok(())
    } else {
        Err(FinalizeValidateError::Generic)
    }
}

/// Python truthiness for JSON-shaped values.
pub fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int != 0
            } else if let Some(uint) = number.as_u64() {
                uint != 0
            } else if let Some(float) = number.as_f64() {
                float != 0.0
            } else {
                false
            }
        }
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `type(x) is int` — JSON integers only; booleans and floats are refused.
fn strict_int(value: Option<&Value>) -> Option<i128> {
    let number = value?.as_number()?;
    if let Some(int) = number.as_i64() {
        Some(i128::from(int))
    } else {
        number.as_u64().map(i128::from)
    }
}

/// Python `==` over JSON values: numbers compare across bool/int/float
/// (`True == 1`, `1.0 == 1`), containers compare elementwise.
pub fn py_eq(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Bool(a), Value::Number(_)) | (Value::Number(_), Value::Bool(a)) => {
            let expected = if *a { 1 } else { 0 };
            match right_or_left_number(left, right) {
                Some(number) => number_as_i128_or_f64_eq(number, expected),
                None => false,
            }
        }
        (Value::Number(a), Value::Number(b)) => numbers_equal(a, b),
        (Value::String(a), Value::String(b)) => a == b,
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| py_eq(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| py_eq(value, other)))
        }
        _ => false,
    }
}

fn right_or_left_number<'a>(left: &'a Value, right: &'a Value) -> Option<&'a serde_json::Number> {
    if let Some(number) = left.as_number() {
        Some(number)
    } else {
        right.as_number()
    }
}

fn number_as_i128_or_f64_eq(number: &serde_json::Number, expected: i64) -> bool {
    if let Some(int) = number.as_i64() {
        int == expected
    } else if let Some(uint) = number.as_u64() {
        expected >= 0 && uint == expected as u64
    } else if let Some(float) = number.as_f64() {
        float == expected as f64
    } else {
        false
    }
}

fn numbers_equal(a: &serde_json::Number, b: &serde_json::Number) -> bool {
    let a_int = a
        .as_i64()
        .map(i128::from)
        .or_else(|| a.as_u64().map(i128::from));
    let b_int = b
        .as_i64()
        .map(i128::from)
        .or_else(|| b.as_u64().map(i128::from));
    if let (Some(x), Some(y)) = (a_int, b_int) {
        return x == y;
    }
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// Python `str(value)` for the scalar shapes a validator can interpolate
/// into a message. Containers fall back to a Python-repr approximation,
/// which is only reachable for pathological SHA fields.
pub fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int.to_string()
            } else if let Some(uint) = number.as_u64() {
                uint.to_string()
            } else if let Some(float) = number.as_f64() {
                py_float_str(float)
            } else {
                number.to_string()
            }
        }
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => py_repr(value),
    }
}

fn py_float_str(float: f64) -> String {
    if float == float.trunc() && float.abs() < 1e16 {
        format!("{float:.1}")
    } else {
        // Python switches to exponent form at 1e16; `{}` in Rust prints
        // decimal form for large floats. Hexponent approximation is only
        // reachable through non-string SHA fields.
        format!("{float}")
    }
}

fn py_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::String(text) => format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'")),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, value)| {
                    format!(
                        "{}: {}",
                        py_repr(&Value::String(key.clone())),
                        py_repr(value)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Value::Number(_) => py_str(value),
    }
}

fn py_or3<'a>(
    first: Option<&'a Value>,
    second: Option<&'a Value>,
    third: Option<&'a Value>,
) -> Value {
    // Python `a or b or c` yields `c` (even when falsy) when all are falsy.
    if let Some(value) = first {
        if py_truthy(value) {
            return value.clone();
        }
    }
    if let Some(value) = second {
        if py_truthy(value) {
            return value.clone();
        }
    }
    third.cloned().unwrap_or_else(null_value)
}

/// `c.get(key, '')` fed to `re.fullmatch`: a missing key yields `''`, a
/// present non-string is a `TypeError` in Python -> generic.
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

#[derive(Debug, Clone, PartialEq)]
pub struct AssetEntry {
    pub id: i128,
    pub size: i128,
    pub state: Value,
}

/// `asset_map(rows)`. `rows` is the raw `.get(...)` result (`None` = absent,
/// which Python passes as `None` and refuses as `invalid assets`).
pub fn asset_map(
    rows: Option<&Value>,
) -> Result<BTreeMap<String, AssetEntry>, FinalizeValidateError> {
    let Some(Value::Array(items)) = rows else {
        return Err(refusal("invalid assets"));
    };
    let mut out: BTreeMap<String, AssetEntry> = BTreeMap::new();
    let mut ids: BTreeSet<i128> = BTreeSet::new();
    for row in items {
        // `row.get` on a non-dict is an AttributeError in Python -> generic.
        require_object(row)?;
        let ident = strict_int(get(row, "id"));
        need(
            ident.is_some_and(|value| value > 0)
                && !ident.is_some_and(|value| ids.contains(&value)),
            "duplicate/invalid asset ID",
        )?;
        let ident = ident.unwrap_or_default();
        let name_ok = match get(row, "name") {
            Some(Value::String(name)) => {
                fullmatch_char_class(name) && !out.contains_key(name) && name != "." && name != ".."
            }
            _ => false,
        };
        need(name_ok, "duplicate/invalid asset name")?;
        let name = match get(row, "name") {
            Some(Value::String(text)) => text.clone(),
            _ => unreachable!("name_ok guarantees a string"),
        };
        let size = strict_int(get(row, "size"));
        let state_ok =
            get(row, "state").is_some_and(|state| py_eq(state, &Value::from("uploaded")));
        need(
            size.is_some_and(|value| value > 0 && value <= i128::from(MAX_BYTES)) && state_ok,
            "asset bytes/state invalid",
        )?;
        ids.insert(ident);
        out.insert(
            name,
            AssetEntry {
                id: ident,
                size: size.unwrap_or_default(),
                state: get(row, "state").cloned().unwrap_or_else(null_value),
            },
        );
    }
    Ok(out)
}

fn asset_maps_equal(
    left: &BTreeMap<String, AssetEntry>,
    right: &BTreeMap<String, AssetEntry>,
) -> bool {
    left.len() == right.len()
        && left.iter().all(|(name, entry)| {
            right.get(name).is_some_and(|other| {
                entry.id == other.id
                    && entry.size == other.size
                    && py_eq(&entry.state, &other.state)
            })
        })
}

/// `obj = c.get(key) or {}` then `.get(...)` accesses: falsy yields an empty
/// object; a truthy non-object makes Python's `.get` raise -> generic.
fn or_empty_object(
    value: Option<&Value>,
) -> Result<Option<&serde_json::Map<String, Value>>, FinalizeValidateError> {
    match value {
        None => Ok(None),
        Some(candidate) if !py_truthy(candidate) => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(_) => Err(FinalizeValidateError::Generic),
    }
}

fn pin_field<'a>(
    holder: Option<&'a serde_json::Map<String, Value>>,
    map_key: &str,
    field: &str,
) -> Result<Option<&'a Value>, FinalizeValidateError> {
    let Some(map) = holder else {
        return Ok(None);
    };
    match map.get(map_key) {
        // `.get('pin', {})`: the default applies only when the key is absent.
        None => Ok(None),
        Some(Value::Object(pin_map)) => Ok(pin_map.get(field)),
        Some(_) => Err(FinalizeValidateError::Generic),
    }
}

/// `validate_config(c, skip_authority_precheck)` with injectable trusted
/// pins (pack §5 DECISION-2a). Check order is the contract: first failure
/// message wins.
pub fn validate_config(
    config: &Value,
    skip_authority_precheck: bool,
    trusted: &TrustedPins,
) -> Result<(), FinalizeValidateError> {
    require_object(config)?;
    need(
        get(config, "schema").is_some_and(|value| py_eq(value, &Value::from(1))),
        "config schema",
    )?;
    let repository = get_str_for_regex(config, "repository")?;
    need(fullmatch_repository(&repository), "repository")?;
    let source_sha = get_str_for_regex(config, "source_sha")?;
    need(fullmatch_hex(&source_sha, 40), "source SHA")?;
    let version = get_str_for_regex(config, "version")?;
    need(fullmatch_version(&version), "version")?;
    let channel_ok = get(config, "channel").is_some_and(|value| {
        py_eq(value, &Value::from("stable")) || py_eq(value, &Value::from("canary"))
    });
    let tag_matches = channel_ok
        && get(config, "tag")
            .is_some_and(|value| py_eq(value, &Value::from(format!("v{version}"))));
    need(channel_ok && tag_matches, "channel/tag")?;
    for key in ["release_id", "installer_run_id", "ci_run_id"] {
        need(
            strict_int(get(config, key)).is_some_and(|value| value > 0),
            format!("invalid identity {key}"),
        )?;
    }
    let channel = match get(config, "channel") {
        Some(Value::String(text)) => text.clone(),
        _ => return Err(FinalizeValidateError::Generic),
    };
    let tag = match get(config, "tag") {
        Some(Value::String(text)) => text.clone(),
        _ => return Err(FinalizeValidateError::Generic),
    };
    need(
        get(config, "artifact_origin").is_some_and(|value| py_eq(value, &Value::from(ORIGIN)))
            && get(config, "artifact_base").is_some_and(|value| {
                py_eq(
                    value,
                    &Value::from(format!("{ORIGIN}/v{version}/{channel}")),
                )
            }),
        "permanent artifact origin/base",
    )?;
    need(
        get(config, "proof_base").is_some_and(|value| {
            py_eq(
                value,
                &Value::from(format!(
                    "https://github.com/{repository}/releases/download/{tag}"
                )),
            )
        }),
        "GitHub proof base",
    )?;
    for key in [
        "launcher_public_key",
        "release_public_key",
        "inventory_sha256",
    ] {
        let text = get_str_for_regex(config, key)?;
        need(fullmatch_hex(&text, 64), format!("invalid trusted {key}"))?;
    }
    let expected = asset_map(get(config, "expected_assets"))?;
    let expected_names: BTreeSet<String> = expected.keys().cloned().collect();
    need(
        expected_names == names(config)?,
        "complete expected asset set",
    )?;
    let has_credentials = config
        .as_object()
        .map(|map| {
            map.keys().any(|key| {
                matches!(
                    key.to_lowercase().as_str(),
                    "token" | "password" | "secret" | "authorization"
                )
            })
        })
        .unwrap_or(false);
    need(!has_credentials, "credentials must stay in memory")?;
    // `c.get('min_version') or ''` then fullmatch.
    let min_version = match get(config, "min_version") {
        None => String::new(),
        Some(value) if !py_truthy(value) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => return Err(FinalizeValidateError::Generic),
    };
    need(fullmatch_version(&min_version), "minimum version")?;

    let helper = or_empty_object(get(config, "helper"))?;
    let helper_path_value = helper
        .and_then(|map| map.get("path"))
        .cloned()
        .unwrap_or_else(null_value);
    let helper_resolved = nonstrict_resolve(Path::new(&py_str(&helper_path_value)));
    let helper_sha = pin_field(helper, "pin", "sha256")?
        .cloned()
        .unwrap_or_else(null_value);
    need(
        helper_resolved == lexical_normalize(Path::new(&trusted.helper_path))
            && py_eq(&helper_sha, &Value::from(trusted.helper_sha256.clone())),
        "only the reviewed revision-8 helper may be used",
    )?;

    let signer = or_empty_object(get(config, "signer"))?;
    let signer_path_value = signer
        .and_then(|map| map.get("path"))
        .cloned()
        .unwrap_or_else(null_value);
    let signer_resolved = nonstrict_resolve(Path::new(&py_str(&signer_path_value)));
    let signer_sha = pin_field(signer, "pin", "sha256")?
        .cloned()
        .unwrap_or_else(null_value);
    let signer_bytes = pin_field(signer, "pin", "bytes")?
        .cloned()
        .unwrap_or_else(null_value);
    need(
        signer_resolved == lexical_normalize(Path::new(&trusted.signer_path))
            && py_eq(&signer_sha, &Value::from(trusted.signer_sha256.clone()))
            && py_eq(&signer_bytes, &trusted.signer_bytes),
        "only the read-only trusted native CLI copy may be used",
    )?;

    let source_root_value = match get(config, "release_source_root") {
        Some(value) if py_truthy(value) => value.clone(),
        _ => Value::String(String::new()),
    };
    let source_root = Path::new(&py_str(&source_root_value)).to_path_buf();
    need(
        source_root.is_absolute()
            && source_root.is_dir()
            && !source_root
                .symlink_metadata()
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false),
        "release source root missing",
    )?;

    let signing = or_empty_object(get(config, "release_cli"))?;
    let signing_sha_value = signing
        .and_then(|map| map.get("sha256"))
        .cloned()
        .unwrap_or_else(null_value);
    let signing_sha_text = if py_truthy(&signing_sha_value) {
        py_str(&signing_sha_value)
    } else {
        String::new()
    };
    need(
        fullmatch_hex(&signing_sha_text, 64),
        "the signing CLI pin is missing",
    )?;
    let signing_bytes = signing.and_then(|map| map.get("bytes"));
    need(
        strict_int(signing_bytes).is_some_and(|value| value > 0),
        "the signing CLI byte length is missing",
    )?;

    if !skip_authority_precheck {
        precheck_authority(config, None)?;
    }
    Ok(())
}

/// `authority_shas(c, snapshot)`: live snapshot wins over the nested
/// `authority` object, which wins over top-level keys; source is always
/// `c.source_sha`. Python `or` fallthrough (empty string falls back) is
/// reproduced via [`py_or3`].
pub fn authority_shas(
    config: &Value,
    snapshot: Option<&Value>,
) -> Result<AuthorityShas, FinalizeValidateError> {
    require_object(config)?;
    if let Some(snap) = snapshot {
        require_object(snap)?;
    }
    let authority_map = match get(config, "authority") {
        Some(Value::Object(map)) => Some(map),
        _ => None,
    };
    let auth_get = |key: &str| authority_map.and_then(|map| map.get(key));
    let live = |row_key: &str, field: &str| -> Result<Option<Value>, FinalizeValidateError> {
        let Some(snap) = snapshot else {
            return Ok(None);
        };
        match get(snap, row_key) {
            None => Ok(None),
            Some(value) if !py_truthy(value) => Ok(None),
            Some(Value::Object(map)) => Ok(map.get(field).cloned()),
            Some(_) => Err(FinalizeValidateError::Generic),
        }
    };
    let live_main = live("main", "sha")?;
    let live_tag = live("tag", "sha")?;
    let live_target = live("release", "target_commitish")?;
    Ok(AuthorityShas {
        main: py_or3(
            live_main.as_ref(),
            auth_get("main_sha"),
            get(config, "main_sha"),
        ),
        tag: py_or3(
            live_tag.as_ref(),
            auth_get("tag_sha"),
            get(config, "tag_sha"),
        ),
        source: get(config, "source_sha")
            .cloned()
            .unwrap_or_else(null_value),
        draft_target: py_or3(
            live_target.as_ref(),
            auth_get("draft_target_commitish"),
            get(config, "draft_target_commitish"),
        ),
    })
}

pub fn authority_message(shas: &AuthorityShas, reason: &str) -> String {
    format!(
        "{reason}: main={} tag={} source={} draft_target={}",
        py_str(&shas.main),
        py_str(&shas.tag),
        py_str(&shas.source),
        py_str(&shas.draft_target)
    )
}

/// `precheck_authority(c, snapshot)`. Returns `None` for the Python early
/// return (no snapshot and nothing configured).
pub fn precheck_authority(
    config: &Value,
    snapshot: Option<&Value>,
) -> Result<Option<AuthorityShas>, FinalizeValidateError> {
    require_object(config)?;
    let authority_is_dict = matches!(get(config, "authority"), Some(Value::Object(_)));
    let any_configured = ["main_sha", "tag_sha", "draft_target_commitish", "authority"]
        .iter()
        .any(|key| get(config, key).is_some());
    let configured = authority_is_dict || any_configured;
    if snapshot.is_none() && !configured {
        return Ok(None);
    }
    let shas = authority_shas(config, snapshot)?;
    if snapshot.is_none() {
        for (key, value) in [
            ("main", &shas.main),
            ("tag", &shas.tag),
            ("draft_target", &shas.draft_target),
        ] {
            let text = if py_truthy(value) {
                py_str(value)
            } else {
                String::new()
            };
            need(fullmatch_hex(&text, 40), format!("authority tuple {key}"))?;
        }
    }
    if shas.values().iter().any(|value| !py_truthy(value)) {
        return Err(refusal(format!(
            "{}; refusing before any asset download",
            authority_message(&shas, "stale authority tuple: main/tag/source SHA differs")
        )));
    }
    // `len(set(values))` in Python raises TypeError on unhashable values.
    if shas
        .values()
        .iter()
        .any(|value| matches!(value, Value::Array(_) | Value::Object(_)))
    {
        return Err(FinalizeValidateError::Generic);
    }
    let mut distinct: Vec<&Value> = Vec::new();
    for value in shas.values() {
        if !distinct.iter().any(|seen| py_eq(seen, value)) {
            distinct.push(value);
        }
    }
    if distinct.len() != 1 {
        return Err(refusal(format!(
            "{}; refusing before any asset download",
            authority_message(&shas, "stale authority tuple: main/tag/source SHA differs")
        )));
    }
    Ok(Some(shas))
}

/// `validate_authority(c, s, draft)`. The Python loop tuple is built up
/// front, so `ci_run_id`/`installer_run_id`/`tag` are fetched before any
/// row check; `source_sha` is fetched lazily per comparison (short-circuit
/// `and`), exactly as in the source expression.
pub fn validate_authority(
    config: &Value,
    snapshot: &Value,
    draft: bool,
) -> Result<AuthorityShas, FinalizeValidateError> {
    require_object(config)?;
    require_object(snapshot)?;
    let shas = authority_shas(config, Some(snapshot))?;
    need(
        py_eq(&shas.main, &shas.tag)
            && py_eq(&shas.main, &shas.source)
            && py_eq(&shas.main, &shas.draft_target),
        authority_message(&shas, "main/tag/source SHA differs"),
    )?;
    let ci_ident = require_key(config, "ci_run_id")?.clone();
    let installer_ident = require_key(config, "installer_run_id")?.clone();
    let tag_value = require_key(config, "tag")?.clone();
    let rows: [(&str, Value, Value, &str, &[&str]); 2] = [
        (
            "ci",
            ci_ident,
            Value::from("main"),
            ".github/workflows/ci.yml",
            &["push"],
        ),
        (
            "installer",
            installer_ident,
            tag_value,
            ".github/workflows/installer.yml",
            &["push", "workflow_dispatch"],
        ),
    ];
    for (label, ident, branch, path, events) in rows {
        let row = require_key(snapshot, label)?;
        require_object(row)?;
        let mut ok = py_eq(get(row, "id").unwrap_or(&Value::Null), &ident);
        if ok {
            let source = require_key(config, "source_sha")?;
            ok = py_eq(get(row, "head_sha").unwrap_or(&Value::Null), source);
        }
        if ok {
            ok = py_eq(get(row, "head_branch").unwrap_or(&Value::Null), &branch);
        }
        if ok {
            ok = py_eq(get(row, "path").unwrap_or(&Value::Null), &Value::from(path));
        }
        if ok {
            let event = get(row, "event").unwrap_or(&Value::Null);
            ok = events
                .iter()
                .any(|candidate| py_eq(event, &Value::from(*candidate)));
        }
        if ok {
            ok = py_eq(
                get(row, "status").unwrap_or(&Value::Null),
                &Value::from("completed"),
            );
        }
        if ok {
            ok = py_eq(
                get(row, "conclusion").unwrap_or(&Value::Null),
                &Value::from("success"),
            );
        }
        need(ok, format!("{label} authority differs"))?;
    }
    let release = require_key(snapshot, "release")?;
    require_object(release)?;
    let null = Value::Null;
    let mut ok = {
        let release_id = require_key(config, "release_id")?;
        py_eq(get(release, "id").unwrap_or(&null), release_id)
    };
    if ok {
        let tag = require_key(config, "tag")?;
        ok = py_eq(get(release, "tag_name").unwrap_or(&null), tag);
    }
    if ok {
        let source = require_key(config, "source_sha")?;
        ok = py_eq(get(release, "target_commitish").unwrap_or(&null), source);
    }
    if ok {
        ok = matches!(get(release, "draft"), Some(Value::Bool(flag)) if *flag == draft);
    }
    need(ok, "release identity/state differs")?;
    let release_assets = asset_map(get(release, "assets"))?;
    let expected_assets = asset_map(Some(require_key(config, "expected_assets")?))?;
    need(
        asset_maps_equal(&release_assets, &expected_assets),
        "release asset identity changed",
    )?;
    if !draft {
        let channel = require_key(config, "channel")?;
        let want_prerelease = py_eq(channel, &Value::from("canary"));
        let ok = matches!(get(release, "prerelease"), Some(Value::Bool(flag)) if *flag == want_prerelease);
        need(ok, "published channel state differs")?;
    }
    Ok(shas)
}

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
