//! The call-failure shape and the JSON-RPC answer helpers.
//!
//! Extracted from `mcp.rs` (seam groups G19 and G26). [`CallFailure`] is re-exported by the parent
//! (`crate::mcp::CallFailure` is unchanged), and the helper bindings are re-exported privately so
//! `mcp::dispatch` keeps importing them from `super`.

use rmcp::model::ErrorCode;
use rmcp::ErrorData as McpError;
use serde_json::{json, Value};

/// Why one call failed, in the shape each surface renders.
///
/// `Arguments` and `Internal` are protocol errors on both surfaces; `Denied` is the authorization
/// denial, with the code the console path shares with an operator's client; `Refused` is a
/// capability's answer and stays a tool-level `isError` result where MCP is spoken. Approval
/// decisions are tool-level results from the approval policy gate, not a `CallFailure` variant.
pub(crate) enum CallFailure {
    Arguments(String),
    /// A protocol `-32602` argument error that also carries structured facts (e.g.
    /// `{"code": "task_title_invalid"}`) in the JSON-RPC error's `data`.
    ArgumentsNamed(String, Value),
    Refused(String),
    /// A refusal that also names structured facts in the result's `structuredContent`.
    RefusedNamed(String, Value),
    Internal(String),
    Denied(String),
}

impl CallFailure {
    /// The JSON-RPC code an authorization or protocol error carries.
    pub(super) fn code(&self) -> i32 {
        match self {
            CallFailure::Arguments(_) | CallFailure::ArgumentsNamed(..) => {
                ErrorCode::INVALID_PARAMS.0
            }
            CallFailure::Internal(_) => ErrorCode::INTERNAL_ERROR.0,
            CallFailure::Denied(_) => -32001,
            CallFailure::Refused(_) | CallFailure::RefusedNamed(..) => ErrorCode::INTERNAL_ERROR.0,
        }
    }

    pub(super) fn message(&self) -> &str {
        match self {
            CallFailure::Arguments(message)
            | CallFailure::ArgumentsNamed(message, _)
            | CallFailure::Refused(message)
            | CallFailure::RefusedNamed(message, _)
            | CallFailure::Internal(message)
            | CallFailure::Denied(message) => message,
        }
    }

    /// The rmcp error the loopback MCP surface returns.
    pub(super) fn into_mcp_error(self) -> McpError {
        match self {
            CallFailure::Arguments(message) => McpError::invalid_params(message, None),
            CallFailure::ArgumentsNamed(message, data) => {
                McpError::invalid_params(message, Some(data))
            }
            CallFailure::Internal(message) => McpError::internal_error(message, None),
            CallFailure::Denied(message) => McpError::new(ErrorCode(-32001), message, None),
            CallFailure::Refused(message) | CallFailure::RefusedNamed(message, _) => {
                McpError::internal_error(message, None)
            }
        }
    }
}

/// A JSON-RPC 2.0 success answer.
pub(super) fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// A JSON-RPC 2.0 error answer.
pub(super) fn jsonrpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

/// A JSON-RPC 2.0 error answer with structured `error.data` (a stable refusal code beside the
/// protocol `-32602`, e.g. `task_title_invalid`).
pub(super) fn jsonrpc_error_data(id: Value, code: i32, message: &str, data: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message, "data": data },
    })
}

/// The field `serde_json` named, when it named one — and never anything else in its message.
///
/// The three shapes this accepts are the three `serde` writes WITHOUT a value: an unknown key, a missing key,
/// and a wrong TYPE (which names the type it wanted, not the bytes it got).
pub(super) fn named_field(error: &serde_json::Error) -> Option<String> {
    let message = error.to_string();
    let quoted = |marker: &str| -> Option<String> {
        let rest = message.strip_prefix(marker)?;
        let rest = rest.strip_prefix('`')?;
        rest.split('`').next().map(str::to_owned)
    };
    if let Some(field) = quoted("unknown field ") {
        return Some(field);
    }
    if let Some(field) = quoted("missing field ") {
        return Some(field);
    }
    // `invalid type: <the type found>, expected <the type wanted>` — a type, not a value. The message
    // continues with the position ("at line 1 column 12"), which is not the field's name; the guard is
    // that the whole tail is a TYPE word.
    let rest = message.strip_prefix("invalid type: ")?;
    let found = rest.split(',').next()?.trim();
    if found.contains('"') || found.contains('(') || found.contains('{') {
        return None;
    }
    // `invalid type: string, expected u64` names no key at all, so it cannot help a caller; what it CAN
    // honestly say is what the schema wanted, which the caller can compare with what it sent.
    Some(format!(
        "(expected {})",
        rest.split("expected ").nth(1)?.trim()
    ))
}
