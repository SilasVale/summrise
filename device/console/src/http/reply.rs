//! Reading a device's answer: the tool result inside its envelope, the text it carries, and the
//! numeric error detail the audit keeps.
//!
//! Split from `http.rs` (R1 fifth cut) as the generic Reply-reading seam the audit/journal routes
//! share. The console MCP proxy's refusal classification and the run-fact readers retired with the
//! proxy in S5 P3.

use serde_json::Value;

use crate::channels::Reply;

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
