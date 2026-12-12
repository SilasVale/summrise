//! Reading a device's answer: the tool result inside its envelope, the text it carries, the
//! numeric error detail the audit keeps, and the status a refused tool earns.
//!
//! Split from `http.rs` (R1 fifth cut) as the generic Reply-reading seam every proxied tool
//! shares. `runs.rs` reads a run's own facts through it, `audit.rs` reads journal answers through
//! it, and the proxy in `http.rs` writes the audit line from it. Its reach into the rest of the
//! parent is read-only: the bounded-detail helper kept there for other messages
//! (`bounded_detail`) and the run facts (`run_detail`, `run_failed`).

use axum::http::StatusCode;
use serde_json::Value;

use crate::channels::Reply;

use super::runs::{run_detail, run_failed};
use super::bounded_detail;

/// The only fact about a device answer the audit may keep: its numeric JSON-RPC error code.
///
/// A successful result says nothing beyond the `mcp` kind. An error envelope is a JSON-RPC answer
/// and is forwarded whole to the operator, but only its code spans the "no payload body" line: the
/// message and `data` are the operator's content.
pub(super) fn reply_detail(reply: &Reply) -> Option<String> {
    match reply {
        Reply::Result(_) => None,
        Reply::Error(error) => Some(
            match error
                .get("error")
                .and_then(|body| body.get("code"))
                .and_then(Value::as_i64)
            {
                Some(code) => format!("jsonrpc error {code}"),
                None => "device error".to_owned(),
            },
        ),
    }
}

/// The JSON-RPC code a device's error envelope carries, when it is one.
pub(super) fn error_code(reply: &Reply) -> Option<i64> {
    match reply {
        Reply::Error(error) => error
            .get("error")
            .and_then(|body| body.get("code"))
            .and_then(Value::as_i64),
        Reply::Result(_) => None,
    }
}

/// The message a device's JSON-RPC error carries, when it is one.
///
/// The console forwards the error envelope whole, so the message sits under `error`; the direct
/// shape is accepted too, because a caller reading only the message should not depend on the wrap.
pub(super) fn error_message(reply: &Reply) -> Option<&str> {
    let Reply::Error(error) = reply else {
        return None;
    };
    error
        .get("error")
        .and_then(|body| body.get("message"))
        .or_else(|| error.get("message"))
        .and_then(Value::as_str)
}

/// The tool result inside a device answer: MCP's `{content, isError}`.
///
/// A device's answer to `tools/call` is its JSON-RPC response envelope
/// (`{"jsonrpc":"2.0","id":N,"result":{...}}`), and the console forwards that envelope unchanged to
/// `/mcp`, where the page reads `body.result.isError` (`terminal.ts`). The audit must read the same
/// nesting. An unwrapped result is accepted too, so a caller that already picked the result out does
/// not have to rebuild the envelope.
pub(super) fn tool_result(reply: &Reply) -> Option<&Value> {
    let Reply::Result(response) = reply else {
        return None;
    };
    Some(response.get("result").unwrap_or(response))
}

/// The first text item of a tool result, when it carries one.
///
/// MCP's tool result is `{content, isError}`; a run puts its JSON body in the first text item, and
/// every tool-level refusal puts its sentence there.
pub(super) fn tool_text(reply: &Reply) -> Option<&str> {
    tool_result(reply)?
        .get("content")?
        .get(0)?
        .get("text")?
        .as_str()
}

/// The status the audit gives a tool that answered with a failure.
///
/// MCP carries a tool-level failure inside a successful exchange: the result has `isError: true`
/// and the reason in its text, and it is still HTTP 200 because a non-2xx would look like a
/// transport failure to an MCP client. A device that predates that rule answers a refused
/// `tools/call` with a JSON-RPC error envelope instead. Both are a refusal here. **424 Failed
/// Dependency** is this console's word for "the call reached the tool and the tool refused": not a
/// transport answer (5xx), and not a green row.
pub(super) const TOOL_REFUSED_STATUS: StatusCode = StatusCode::FAILED_DEPENDENCY;

/// Why a `tools/call` is a failure, when it is.
///
/// Two wire shapes mean the same thing and both must be recorded as a failure:
///
/// - MCP's tool-level error: a result with `isError: true`, reason in its text. The result sits
///   inside the device's JSON-RPC response envelope.
/// - An older device's answer: a JSON-RPC error envelope for a `tools/call`. A refusal is the only
///   reason a device has to answer a well-formed tool call with an envelope, so it is a refusal
///   too. A protocol error on `ping`/`initialize`/`tools/list` is not a tool call and keeps 200.
///
/// A `runs.exec` that exited non-zero (or that the timeout killed) is a failure even when a device
/// predates `isError`: the run's own exit facts say so.
///
/// The reason is bounded exactly like the device messages other details keep — the audit never
/// carries a payload body, and a tool's error text is the tool's content.
pub(super) fn tool_failure(reply: &Reply, tool: Option<&str>) -> Option<String> {
    let tool = tool?;
    if let Reply::Error(_) = reply {
        // The envelope's message is the device's own sentence. Its `data` is still not the audit's:
        // only the message, bounded, is kept.
        return Some(
            error_message(reply)
                .map(bounded_detail)
                .or_else(|| reply_detail(reply))
                .unwrap_or_else(|| "the tool refused".to_owned()),
        );
    }
    let result = tool_result(reply)?;
    let marked = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let failed_run = tool == "runs.exec" && run_failed(reply);
    if !marked && !failed_run {
        return None;
    }
    // A run's own metadata is the better reason when its body parses; otherwise the device's text
    // is already the sentence a client would show.
    let reason = if tool == "runs.exec" {
        run_detail(reply)
    } else {
        None
    }
    .or_else(|| tool_text(reply).map(bounded_detail))
    .unwrap_or_else(|| "the tool refused".to_owned());
    Some(bounded_detail(&reason))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tool_result_that_failed_is_read_from_iserror_or_the_run_exit() {
        let tool = |text: &str, is_error: bool| {
            Reply::Result(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "content": [{ "type": "text", "text": text }],
                    "isError": is_error,
                },
            }))
        };
        // MCP's own marker: the device says the tool refused, and its text is the reason.
        assert_eq!(
            tool_failure(
                &tool("runs.exec: program not found", true),
                Some("runs.exec")
            )
            .as_deref(),
            Some("runs.exec: program not found")
        );
        assert_eq!(
            tool_failure(&tool("files: no such file", true), Some("files.read")).as_deref(),
            Some("files: no such file")
        );
        // A run's exit code is the fact an older device still answers with.
        assert_eq!(
            tool_failure(
                &tool(
                    r#"{"id":"r-2","exit_code":2,"timed_out":false,"duration_ms":7}"#,
                    false
                ),
                Some("runs.exec")
            )
            .as_deref(),
            Some("run r-2 exited 2 in 7 ms")
        );
        assert_eq!(
            tool_failure(
                &tool(
                    r#"{"id":"r-3","exit_code":null,"timed_out":true,"duration_ms":10}"#,
                    false
                ),
                Some("runs.exec")
            )
            .as_deref(),
            Some("run r-3 timed out after 10 ms")
        );
        // Zero is the only success, and a result that is not a tool failure stays detail-less.
        assert_eq!(
            tool_failure(
                &tool(r#"{"id":"r-1","exit_code":0,"timed_out":false}"#, false),
                Some("runs.exec")
            ),
            None
        );
        assert_eq!(
            tool_failure(&tool(r#"{"content":"hi"}"#, false), Some("files.read")),
            None
        );
        // A reason is bounded like every other detail: the audit never carries a body.
        let long = "x".repeat(200);
        assert_eq!(
            tool_failure(&tool(&long, true), Some("files.read"))
                .expect("a failure")
                .chars()
                .count(),
            64
        );
    }

    /// **THE FALLBACK THE FLEET NEEDS.** A device that predates `isError` refuses a `tools/call`
    /// with a JSON-RPC error envelope. That is a refusal, not a green answer; its message is the
    /// reason and its `data` is not the audit's. A protocol error on ping/initialize/tools/list is
    /// not a tool call at all, so it is not a tool refusal.
    #[test]
    fn a_tool_call_error_envelope_is_a_refusal_with_its_bounded_message() {
        let envelope = |message: &str| {
            Reply::Error(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "error": { "code": -32603, "message": message, "data": {"detail": "SECRET DATA"} },
            }))
        };
        assert_eq!(
            tool_failure(&envelope("runs.exec: program not found"), Some("runs.exec")).as_deref(),
            Some("runs.exec: program not found")
        );
        assert_eq!(
            tool_failure(&envelope("files: no such file"), Some("files.read")).as_deref(),
            Some("files: no such file")
        );
        // Not a tool call: ping, initialize and tools/list keep their own 200 answer.
        assert_eq!(
            tool_failure(&envelope("runs.exec: program not found"), None),
            None
        );
        // The message is bounded exactly like a tool result's text.
        assert_eq!(
            tool_failure(&envelope(&"y".repeat(200)), Some("files.read"))
                .expect("a refusal")
                .chars()
                .count(),
            64
        );
        // A message-less envelope still names a refusal rather than returning None.
        assert_eq!(
            tool_failure(
                &Reply::Error(json!({"error": {"code": -32603}})),
                Some("files.read")
            )
            .as_deref(),
            Some("jsonrpc error -32603")
        );
    }
}
