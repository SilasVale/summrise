//! The mapping half of the finalize validators: the pointer-URL redirect
//! rule, `validate_mapping` and its local helpers. Extracted verbatim from
//! `finalize_validate.rs` as a split cut; the parent module header keeps
//! the pack/deviation register and re-exports the public names so their
//! module paths are unchanged.

use std::path::{Component, Path};

use serde_json::Value;

use super::core::{need, refusal};
use super::paths::{lexical_normalize, nonstrict_resolve};
use super::py_value::{get, null_value, py_eq, py_str, require_key, require_object};
use super::{pin, FinalizeValidateError, ORIGIN};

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
