//! The JSON-RPC frame router, extracted from `mcp.rs` (seam group G14).
//!
//! Every door that carries one tool call lands here: `dispatch`/`handle`/
//! `handle_acknowledged` parse and route the frame, then hand the call to
//! `call::execute_call` for the one policy pass.
//! This is an inherent `impl DeviceServer` block, so the methods keep their
//! `crate::mcp::DeviceServer` paths; nothing here is re-exported under a new name.

use rmcp::model::{CallToolResult, ContentBlock, ErrorCode};
use serde_json::{json, Value};

use super::{jsonrpc_error, jsonrpc_result, Answer, Call, CallFailure, Caller, DeviceServer};
use crate::remote::CallControl;

impl DeviceServer {
    /// One tool call, after the door has parsed whatever carried it.
    ///
    /// The MCP door turns `tools/call` into this, the console channel turns its frame into this,
    /// and the mesh turns its admitted request into this. Everything after is the same: policy,
    /// the journal pair, the capability or plugin, and the answer.
    #[cfg(test)]
    pub(crate) async fn dispatch(&self, call: Call<'_>) -> Answer {
        self.dispatch_controlled(call, None).await
    }

    /// [`DeviceServer::dispatch`] with a target-side deadline/cancel control (O10). The local
    /// doors pass `None`; the mesh answer path passes the control it computed from the frame.
    pub(crate) async fn dispatch_controlled(
        &self,
        call: Call<'_>,
        control: Option<CallControl>,
    ) -> Answer {
        let (outcome, journal_seq) = self
            .execute_call(call.tool, call.arguments, call.caller, control)
            .await;
        Answer {
            outcome,
            journal_seq,
        }
    }

    pub(crate) async fn handle(&self, request: &Value, caller: Caller<'_>) -> Value {
        self.handle_acknowledged(request, caller).await.0
    }

    /// [`DeviceServer::handle`] with a target-side deadline/cancel control (O10).
    pub(crate) async fn handle_controlled(
        &self,
        request: &Value,
        caller: Caller<'_>,
        control: Option<CallControl>,
    ) -> Value {
        self.handle_acknowledged_controlled(request, caller, control)
            .await
            .0
    }

    pub(crate) async fn handle_acknowledged(
        &self,
        request: &Value,
        caller: Caller<'_>,
    ) -> (Value, Option<u64>) {
        self.handle_acknowledged_controlled(request, caller, None)
            .await
    }

    pub(crate) async fn handle_acknowledged_controlled(
        &self,
        request: &Value,
        caller: Caller<'_>,
        control: Option<CallControl>,
    ) -> (Value, Option<u64>) {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str);
        let Some(method) = method else {
            return (
                jsonrpc_error(id, ErrorCode::INVALID_REQUEST.0, "invalid request"),
                None,
            );
        };

        match method {
            "initialize" => (
                jsonrpc_result(
                    id,
                    json!({
                        "protocolVersion": "2025-06-18",
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": {
                            "name": "summrise-device",
                            "version": env!("CARGO_PKG_VERSION"),
                        },
                    }),
                ),
                None,
            ),
            "ping" => (jsonrpc_result(id, json!({})), None),
            "tools/list" => (
                jsonrpc_result(id, json!({ "tools": self.advertised_tools() })),
                None,
            ),
            "tools/call" => {
                let params = request.get("params");
                let name = params
                    .and_then(|params| params.get("name"))
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty());
                let Some(name) = name else {
                    return (
                        jsonrpc_error(
                            id,
                            ErrorCode::INVALID_PARAMS.0,
                            "invalid params: tools/call requires params.name",
                        ),
                        None,
                    );
                };
                let arguments = params
                    .and_then(|params| params.get("arguments"))
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();

                let Answer {
                    outcome,
                    journal_seq,
                } = self
                    .dispatch_controlled(
                        Call {
                            tool: name,
                            arguments,
                            caller,
                        },
                        control,
                    )
                    .await;
                let response = match outcome {
                    Ok(result) => match serde_json::to_value(&result) {
                        Ok(result) => jsonrpc_result(id, result),
                        Err(error) => jsonrpc_error(
                            id,
                            ErrorCode::INTERNAL_ERROR.0,
                            &format!("the tool result could not be serialized: {error}"),
                        ),
                    },
                    // A capability refusal is MCP's tool-level error, not a protocol failure.
                    // A refusal that names facts carries them in `structuredContent`, beside the
                    // sentence a person reads.
                    Err(CallFailure::Refused(message)) => {
                        let result = CallToolResult::error(vec![ContentBlock::text(message)]);
                        match serde_json::to_value(&result) {
                            Ok(result) => jsonrpc_result(id, result),
                            Err(error) => jsonrpc_error(
                                id,
                                ErrorCode::INTERNAL_ERROR.0,
                                &format!("the tool refusal could not be serialized: {error}"),
                            ),
                        }
                    }
                    Err(CallFailure::RefusedNamed(message, data)) => {
                        let mut result = CallToolResult::error(vec![ContentBlock::text(message)]);
                        result.structured_content = Some(data);
                        match serde_json::to_value(&result) {
                            Ok(result) => jsonrpc_result(id, result),
                            Err(error) => jsonrpc_error(
                                id,
                                ErrorCode::INTERNAL_ERROR.0,
                                &format!("the tool refusal could not be serialized: {error}"),
                            ),
                        }
                    }
                    Err(failure) => jsonrpc_error(id, failure.code(), failure.message()),
                };
                (response, journal_seq)
            }
            _ => (
                jsonrpc_error(
                    id,
                    ErrorCode::METHOD_NOT_FOUND.0,
                    &format!("method not found: {method}"),
                ),
                None,
            ),
        }
    }
}
