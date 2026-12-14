//! The remote-response validator: an envelope is believed only when it is well formed, known and
//! about the target that was actually asked for.

use serde_json::{Map, Value};

use summrise_kiln::envelope::{is_error_code, is_known_kind, FIELD_REQUEST_ID};

use super::{ToolOutcome, ToolSpec};

pub(super) fn known_state(state: &str) -> bool {
    matches!(
        state,
        "queued" | "running" | "succeeded" | "failed" | "cancelled" | "unknown"
    )
}

/// The request id actually placed on the wire. It is computed once by
/// `argv_for`; reading it back here guarantees the echoed id is byte-for-byte
/// the one the remote side received.
pub(super) fn argv_request_id(argv: &[String]) -> Option<&str> {
    argv.iter()
        .position(|arg| arg == "--request-id")
        .and_then(|index| argv.get(index + 1))
        .map(String::as_str)
}

/// Shared remote-response validator.
///
/// An `ok:false` envelope is a typed remote failure whatever its `kind`: a
/// valid `code` is preserved so `not_found`, `busy`, `preflight_failed`, etc.
/// reach the MCP client as themselves. Only a missing/malformed code is a
/// `protocol` failure. For `ok:true`, the `kind` must be exactly the expected
/// kind for this tool, and identifier fields — whenever present — must match
/// the ids the caller requested. The top-level `request_id` echo is matched
/// against the id actually placed on the argv, never against response data.
pub(super) fn validate_envelope(
    spec: &ToolSpec,
    arguments: &Map<String, Value>,
    envelope: &Value,
    argv: &[String],
) -> Result<(), ToolOutcome> {
    let ok = match envelope.get("ok") {
        Some(Value::Bool(value)) => *value,
        _ => {
            return Err(ToolOutcome::fail(
                "protocol",
                "the remote response was invalid",
            ))
        }
    };
    if !ok {
        if !is_error_code(envelope.get("code").and_then(Value::as_str).unwrap_or("")) {
            return Err(ToolOutcome::fail(
                "protocol",
                "the remote response code was invalid",
            ));
        }
        return Ok(());
    }
    let kind = envelope.get("kind").and_then(Value::as_str).unwrap_or("");
    if !is_known_kind(kind) || kind != spec.kind {
        return Err(ToolOutcome::fail(
            "protocol",
            "the remote response kind was unexpected",
        ));
    }
    // The additive top-level echo is bound to the id actually sent on the
    // wire, not to a value taken from the response body. A reply naming a
    // different caller's id is refused before any of its data is published.
    if let Some(returned) = envelope.get(FIELD_REQUEST_ID).and_then(Value::as_str) {
        if argv_request_id(argv) != Some(returned) {
            return Err(ToolOutcome::fail(
                "wrong_target",
                "the remote response did not match the requested target",
            ));
        }
    }
    let data = envelope.get("data").unwrap_or(&Value::Null);
    for (field, requested) in [
        ("project", arguments.get("project")),
        ("job_id", arguments.get("job_id")),
        ("request_id", arguments.get("request_id")),
    ] {
        let Some(requested) = requested else { continue };
        let Some(Value::String(returned)) = data.get(field) else {
            continue;
        };
        if returned != requested.as_str().unwrap_or_default() {
            return Err(ToolOutcome::fail(
                "wrong_target",
                "the remote response did not match the requested target",
            ));
        }
    }
    Ok(())
}
