//! Minimal MCP 2025-06-18 stdio dispatcher for the Kiln plugin.
//!
//! Only JSON-RPC response objects are written to stdout by the binary; all
//! diagnostics stay on stderr. Untrusted text is never echoed in an error.

use serde_json::{json, Map, Value};

use crate::plugin::{execute, tool, tools_list, validate_arguments, Executor};

const PROTOCOL_VERSION: &str = "2025-06-18";

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message}
    })
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// Handles one parsed JSON-RPC request. `params` are validated before any
/// broker call; `_meta.summrise_call` is mandatory for `tools/call`.
pub async fn handle_request(executor: &impl Executor, request: Value) -> Value {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return rpc_error(id, -32600, "invalid request");
    }
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return rpc_error(id, -32600, "invalid request");
    };
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    if !params.is_object() {
        return rpc_error(id, -32602, "invalid params");
    }
    match method {
        "initialize" => rpc_result(
            id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "kiln", "version": "0.1.0"}
            }),
        ),
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(id, tools_list()),
        "tools/call" => handle_call(executor, id, &params).await,
        other => rpc_error(id, -32601, &format!("unknown method: {other}")),
    }
}

async fn handle_call(executor: &impl Executor, id: Value, params: &Value) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return rpc_error(id, -32602, "invalid tool name");
    };
    let Some(spec) = tool(name) else {
        return rpc_error(id, -32602, "unknown tool");
    };
    let Some(meta) = params.get("_meta") else {
        return rpc_error(id, -32602, "a summrise_call token is required");
    };
    let call_token = match summrise_plugin_sdk::call_token_from_meta(meta) {
        Ok(token) => token.to_owned(),
        Err(_) => return rpc_error(id, -32602, "a valid summrise_call token is required"),
    };
    let arguments = match params.get("arguments") {
        None => Map::new(),
        Some(Value::Object(arguments)) => arguments.clone(),
        Some(_) => return rpc_error(id, -32602, "arguments must be an object"),
    };
    if let Err(message) = validate_arguments(spec, &arguments) {
        return rpc_error(id, -32602, &message);
    }
    let outcome = execute(executor, spec, &arguments, &call_token).await;
    let text = serde_json::to_string(&outcome.payload)
        .unwrap_or_else(|_| "{\"code\":\"protocol\",\"message\":\"invalid result\"}".to_owned());
    rpc_result(
        id,
        json!({
            "content": [{"type": "text", "text": text}],
            "isError": outcome.is_error
        }),
    )
}
