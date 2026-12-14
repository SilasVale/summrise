//! The manifest's field rules: one validator per field, and the namespaced tool name.

use super::{ManifestError, MAX_ID_BYTES, MAX_NAMESPACE_BYTES, MAX_NAME_CHARS, MAX_TOOL_BYTES};

/// The advertised name of one plugin tool: `<namespace>.<tool>`, with the tool's own charset checked.
///
/// The namespace is checked first so a caller with an unchecked manifest gets the field that is
/// actually wrong, not the segment that was derived from it.
pub fn tool_name(namespace: &str, tool: &str) -> Result<String, ManifestError> {
    if !valid_namespace(namespace) {
        return Err(ManifestError::Namespace {
            namespace: namespace.to_owned(),
        });
    }
    if !valid_tool(tool) {
        return Err(ManifestError::ToolName {
            tool: tool.to_owned(),
        });
    }
    Ok(format!("{namespace}.{tool}"))
}

/// The `id` rule: `[a-z0-9][a-z0-9._-]{2,63}`.
pub(super) fn valid_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    (3..=MAX_ID_BYTES).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes[1..]
            .iter()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
}

/// The `namespace` rule: `[a-z][a-z0-9-]{1,31}`.
pub(super) fn valid_namespace(value: &str) -> bool {
    let bytes = value.as_bytes();
    (2..=MAX_NAMESPACE_BYTES).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

/// The human name rule: 1–64 characters, any character.
pub(super) fn valid_name(value: &str) -> bool {
    let chars = value.chars().count();
    (1..=MAX_NAME_CHARS).contains(&chars)
}

/// The version rule, semver-ish: exactly `x.y.z`, each component a number.
pub(super) fn valid_version(value: &str) -> bool {
    let mut parts = value.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    [major, minor, patch]
        .iter()
        .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The `cwd` rule: relative to the plugin's directory, and never climbing out of it.
pub(super) fn valid_cwd(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    // `Path::is_absolute` answers for the host platform; the checks below also refuse the other
    // platform's rooted spelling, so a manifest written on Windows is refused on Unix for the same
    // reason it is refused on Windows.
    if std::path::Path::new(value).is_absolute()
        || value.starts_with('/')
        || value.starts_with('\\')
    {
        return false;
    }
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        return false;
    }
    !value.split(['/', '\\']).any(|component| component == "..")
}

/// The `env` key rule: `[A-Za-z_][A-Za-z0-9_]*`.
pub(super) fn valid_env_key(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|byte| matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

/// A plugin tool's own name: 1–64 bytes from `[A-Za-z0-9_.-]`.
fn valid_tool(value: &str) -> bool {
    (1..=MAX_TOOL_BYTES).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}
