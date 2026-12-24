//! Gateway-local MCP methods on `/mcp/all`.
//!
//! The fleet gateway answers `initialize` and `ping` itself, probes the protocol era before a
//! legacy client falls back, and refuses unsupported methods. Keeping that table here leaves the
//! caller's routing flow readable and the caller file under its monolith cap.

use serde_json::{json, Value};

use super::caller::{fleet_initialize_result, jsonrpc_error_body};

/// What the gateway answers itself for a fleet MCP method.
pub(super) enum LocalAnswer {
    /// `tools/call` or `tools/list`: continue to the target dial.
    Continue,
    /// `initialize` / `ping`: answer and write the caller's ok audit row.
    Ok(Value),
    /// An unsupported method: answer `-32601` and write its refused audit row.
    Unsupported(Value),
    /// A protocol-era negotiation probe: answer `-32601` so the client falls back to `initialize`,
    /// with no call row in Activity (handshake negotiation, not an AI action or a refusal).
    Probe(Value),
}

/// Answer an MCP method the gateway owns locally.
pub(super) fn answer(method: &str, id: &Value, scope_devices: &[String]) -> LocalAnswer {
    match method {
        "initialize" => LocalAnswer::Ok(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": fleet_initialize_result(scope_devices),
        })),
        "ping" => LocalAnswer::Ok(json!({ "jsonrpc": "2.0", "id": id, "result": {} })),
        "server/discover" => LocalAnswer::Probe(jsonrpc_error_body(
            id.clone(),
            -32601,
            "server/discover is not supported; use the 2025-06-18 initialize handshake",
        )),
        "tools/call" | "tools/list" => LocalAnswer::Continue,
        _ => LocalAnswer::Unsupported(jsonrpc_error_body(
            id.clone(),
            -32601,
            "the gateway supports initialize, ping, tools/list and tools/call",
        )),
    }
}
