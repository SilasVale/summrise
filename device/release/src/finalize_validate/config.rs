//! The config half of the finalize validators: trust pins, the asset map,
//! and `validate_config`. Extracted verbatim from `finalize_validate.rs`
//! as a split cut; the parent module header keeps the pack/deviation
//! register and re-exports the public names so their module paths are
//! unchanged.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;

use super::core::{need, refusal};
use super::fullmatch::{
    fullmatch_char_class, fullmatch_hex, fullmatch_repository, fullmatch_version, get_str_for_regex,
};
use super::paths::{lexical_normalize, nonstrict_resolve};
use super::py_value::{get, null_value, py_eq, py_str, py_truthy, require_object, strict_int};
use super::{names, precheck_authority, FinalizeValidateError, TrustedPins, MAX_BYTES, ORIGIN};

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

pub(super) fn asset_maps_equal(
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
        "only the reviewed revision-9 helper may be used",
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
