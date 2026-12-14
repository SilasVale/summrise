//! The artifact manifest boundary: a job's SHA-256 entries, rechecked and never truncated.

use serde_json::{json, Map, Value};

use super::ToolOutcome;

const MAX_ARTIFACT_ITEMS: usize = 1000;
const MAX_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;

/// Rechecks an artifact envelope at the MCP boundary. V1 never truncates a
/// collection — the collector refuses above 1000 entries — so there is no
/// `truncated` flag to echo, and any deviation fails closed.
pub(super) fn artifact_payload(
    data: &Value,
    arguments: &Map<String, Value>,
) -> Result<Value, ToolOutcome> {
    let invalid = || ToolOutcome::fail("artifacts_invalid", "the artifact manifest was invalid");
    let requested = arguments
        .get("job_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    if requested.is_empty() || data.get("job_id").and_then(Value::as_str) != Some(requested) {
        return Err(invalid());
    }
    let Some(items) = data.get("items").and_then(Value::as_array) else {
        return Err(invalid());
    };
    if items.len() > MAX_ARTIFACT_ITEMS
        || data.get("total").and_then(Value::as_u64) != Some(items.len() as u64)
    {
        return Err(invalid());
    }
    let mut checked = Vec::with_capacity(items.len());
    for item in items {
        let Some(entry) = item.as_object() else {
            return Err(invalid());
        };
        if entry.len() != 3
            || !entry.contains_key("relative_path")
            || !entry.contains_key("len")
            || !entry.contains_key("sha256")
        {
            return Err(invalid());
        }
        let Some(relative) = entry["relative_path"].as_str() else {
            return Err(invalid());
        };
        if relative.is_empty()
            || relative.len() > 512
            || relative.starts_with('/')
            || relative.contains('\\')
            || relative.split('/').any(|part| part == "..")
        {
            return Err(invalid());
        }
        let Some(len) = entry["len"].as_u64() else {
            return Err(invalid());
        };
        if len > MAX_ARTIFACT_BYTES {
            return Err(invalid());
        }
        let Some(digest) = entry["sha256"].as_str() else {
            return Err(invalid());
        };
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid());
        }
        checked.push(json!({
            "relative_path": relative,
            "len": len,
            "sha256": digest,
        }));
    }
    Ok(json!({"job_id": requested, "items": checked, "total": items.len()}))
}
